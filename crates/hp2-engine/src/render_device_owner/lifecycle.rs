//! Render device lifetime: construction and destruction, viewport creation, resolution
//! and fullscreen targets, lock/unlock, pixel readback and `Exec`.

use super::*;

/// Returns the render resources owned by the current canonical Engine graph.
pub(crate) fn state(access: CoreAccess<'_>) -> RuntimeResult<Rc<RenderOwnerState>> {
    let engine = access
        .owner_context::<crate::core_owner::EngineState>()
        .ok_or_else(|| RuntimeError::new("Canonical Engine render owner state is unavailable"))?;
    Ok(engine.render_resources.clone())
}

#[cfg(feature = "renderer-wgpu")]
pub(super) fn runtime(
    access: CoreAccess<'_>,
    device: *mut UWgpuRenderDevice,
) -> RuntimeResult<Rc<RenderRuntime>> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical WGPU render device"));
    }
    state(access)?.runtime(device as usize)
}

pub(super) unsafe fn construct_wgpu_device(
    access: CoreAccess<'_>,
    object: *mut UObject,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Null canonical WGPU render device"));
    }
    unsafe {
        (BASE.construct)(access, object)?;
    }
    let device = object.cast::<UWgpuRenderDevice>();
    unsafe {
        ptr::addr_of_mut!((*device).rust_device).write_unaligned(ptr::null_mut());
        ptr::addr_of_mut!((*device).metal_view).write_unaligned(ptr::null_mut());
        ptr::addr_of_mut!((*device).native_text_backend).write_unaligned(ptr::null_mut());
        ptr::addr_of_mut!((*device).set_scene_node_call_count).write_unaligned(0);
        ptr::addr_of_mut!((*device).draw2_d_line_call_count).write_unaligned(0);
        ptr::addr_of_mut!((*device).draw_tile_call_count).write_unaligned(0);
        ptr::addr_of_mut!((*device).draw2_d_point_call_count).write_unaligned(0);
        ptr::addr_of_mut!((*device).draw_triangles_call_count).write_unaligned(0);
        ptr::addr_of_mut!((*device).draw_complex_surface_call_count).write_unaligned(0);
        ptr::addr_of_mut!((*device).current_flash_scale).write_unaligned(hp2_abi::FPlane {
            x: 0.5,
            y: 0.5,
            z: 0.5,
            w: 0.0,
        });
        ptr::addr_of_mut!((*device).current_flash_fog).write_unaligned(hp2_abi::FPlane {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        });
        ptr::addr_of_mut!((*device).end_flash_draw_count).write_unaligned(0);
        ptr::addr_of_mut!((*device).gamma).write_unaligned(1.0);
    }
    let owner = state(access)?;
    if let Err(error) = owner.register(device as usize) {
        unsafe {
            (BASE.destroy)(access, object)?;
        }
        return Err(error);
    }
    #[cfg(feature = "renderer-wgpu")]
    if let Err(error) = policy(access, device, ptr::null_mut(), 1, 1).and_then(|adapter| {
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::StaticConstructor).map(|_| ())
    }) {
        owner.unregister(device as usize)?;
        unsafe {
            (BASE.destroy)(access, object)?;
        }
        return Err(error);
    }
    Ok(())
}

pub(super) unsafe fn destroy_render_device(
    access: CoreAccess<'_>,
    object: *mut UObject,
) -> RuntimeResult<()> {
    unsafe {
        if object.is_null() {
            return Err(RuntimeError::new("Null canonical RenderDevice"));
        }
        let device = object.cast::<URenderDevice>();
        if !state(access)?.resources.borrow().contains_key(&(device as usize)) {
            return (BASE.destroy)(access, object);
        }
        destroy(access, device)?;
        state(access)?.unregister(device as usize)?;
        (BASE.destroy)(access, object)
    }
}

pub(super) unsafe fn destroy_wgpu_device(access: CoreAccess<'_>, object: *mut UObject) -> RuntimeResult<()> {
    unsafe {
        if object.is_null() {
            return Err(RuntimeError::new("Null canonical WGPU render device"));
        }
        let device = object.cast::<UWgpuRenderDevice>();
        if state(access)?.resources.borrow().contains_key(&(device as usize)) {
            destroy(access, device.cast())?;
            state(access)?.unregister(device as usize)?;
        }
        (BASE.destroy)(access, object)
    }
}

/// Creates and initializes the canonical RenderDevice for an SDL viewport.
///
/// # Safety
/// `viewport` must be a live canonical SDLViewport owned by the current Engine graph.
#[cfg(any(feature = "native-window", hp2_browser_host))]
pub(crate) unsafe fn create_for_viewport(
    access: CoreAccess<'_>,
    viewport: *mut USDLViewport,
    width: i32,
    height: i32,
    _color_bytes: i32,
    _fullscreen: bool,
) -> RuntimeResult<bool> {
    unsafe {
        if viewport.is_null() {
            return Err(RuntimeError::new("Null canonical SDL viewport"));
        }
        let class = access.native_class("WgpuDrv.WgpuRenderDevice")?;
        let object = { access.construct_object(class, viewport.cast(), 0, 0, ptr::null_mut())? }
            .cast::<UWgpuRenderDevice>();
        {
            ptr::addr_of_mut!((*object).base.viewport).write_unaligned(viewport.cast());
        }
        match init(access, object, viewport, width, height) {
            Ok(true) => {
                {
                    ptr::addr_of_mut!((*viewport).base.ren_dev).write_unaligned(object.cast());
                }
                state(access)?.global_device.set(object.cast());
                Ok(true)
            }
            Ok(false) => {
                {
                    access.conditional_destroy(object.cast())?;
                    access.delete_object(object.cast())?;
                }
                Ok(false)
            }
            Err(error) => {
                let _ = destroy(access, object.cast());
                {
                    access.conditional_destroy(object.cast())?;
                    access.delete_object(object.cast())?;
                }
                Err(error)
            }
        }
    }
}

/// Configures the real renderer surface after viewport sizing has been applied.
///
/// # Safety
/// `device` and `viewport` must be live canonical records in the current Engine graph.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn set_res(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    viewport: *mut UViewport,
    width: i32,
    height: i32,
    _color_bytes: i32,
    _fullscreen: bool,
) -> RuntimeResult<bool> {
    if device.is_null() || viewport.is_null() {
        return Err(RuntimeError::new("Invalid canonical render resize"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let concrete = device.cast::<UWgpuRenderDevice>();
        unsafe {
            ptr::addr_of_mut!((*device).viewport).write_unaligned(viewport.cast());
        }
        let adapter = policy(access, concrete, viewport.cast(), width, height)?;
        let result = with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::SetRes)?;
        Ok(result != 0)
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device, viewport, width, height);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}
/// Returns the live WGPU device's maximum 2D texture dimension.
///
/// # Safety
/// The device and viewport must be live canonical records from this owner.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn max_texture_dimension_2d(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    viewport: *mut UViewport,
) -> RuntimeResult<u32> {
    if device.is_null() || viewport.is_null() {
        return Err(RuntimeError::new("Invalid canonical render device"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let adapter = policy(access, device.cast::<UWgpuRenderDevice>(), viewport.cast(), 1, 1)?;
        adapter.with_resources(|resources| {
            let created = resources
                .created
                .as_ref()
                .ok_or_else(|| RuntimeError::new("Canonical WGPU device is unavailable"))?;
            Ok(created.device.limits().max_texture_dimension_2d)
        })
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = access;
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// A staged target pair. Dropping it leaves the active renderer targets intact.
#[cfg(feature = "native-window")]
pub(crate) struct PreparedFullscreenTargets {
    #[cfg(feature = "renderer-wgpu")]
    targets: hp2_wgpu::PreparedLogicalTargets,
}

/// Preallocates the fullscreen scene targets before committing a resolution.
///
/// # Safety
/// The device and viewport must be live canonical records from this owner.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn prepare_fullscreen_targets(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    viewport: *mut UViewport,
    width: u32,
    height: u32,
) -> RuntimeResult<PreparedFullscreenTargets> {
    if device.is_null() || viewport.is_null() {
        return Err(RuntimeError::new("Invalid canonical render device"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let adapter =
            policy(access, device.cast::<UWgpuRenderDevice>(), viewport.cast(), width as i32, height as i32)?;
        adapter.with_resources(|resources| {
            let created = resources
                .created
                .as_ref()
                .ok_or_else(|| RuntimeError::new("Canonical WGPU device is unavailable"))?;
            let targets = resources
                .loop_state
                .prepare_fullscreen_targets(created, width, height)
                .map_err(|e| RuntimeError::new(&e))?;
            Ok(PreparedFullscreenTargets { targets })
        })
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, width, height);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// Publish staged targets after the renderer and config have accepted the change.
///
/// # Safety
/// The device and viewport must remain live and belong to the same renderer that prepared the targets.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn commit_fullscreen_targets(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    viewport: *mut UViewport,
    staged: PreparedFullscreenTargets,
) -> RuntimeResult<()> {
    if device.is_null() || viewport.is_null() {
        return Err(RuntimeError::new("Invalid canonical render device"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let adapter = policy(access, device.cast::<UWgpuRenderDevice>(), viewport.cast(), 1, 1)?;
        adapter.with_resources(|resources| {
            resources.loop_state.commit_logical_targets(staged.targets);
            Ok(())
        })
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, staged);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// Draw-call counters owned by one canonical WGPU render-device record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg(all(test, feature = "compiled-script-catalog"))]
pub(crate) struct RenderDrawStats {
    pub set_scene_node: i32,
    pub draw_2d_line: i32,
    pub draw_tile: i32,
    pub draw_2d_point: i32,
    pub draw_triangles: i32,
    pub draw_complex_surface: i32,
}

/// Returns the empty string written by `UWgpuRenderDevice::GetStats`.
///
/// The caller converts this text to the target's native `TCHAR` representation.
pub(crate) fn get_stats(device: *mut URenderDevice) -> RuntimeResult<&'static str> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical RenderDevice GetStats target"));
    }
    Ok("")
}

/// Reads the live WGPU draw-call counters from its compiler-probed class record.
///
/// # Safety
/// `device` must be a live canonical `WgpuDrv.WgpuRenderDevice` record.
#[cfg(all(test, feature = "compiled-script-catalog"))]
pub(crate) unsafe fn draw_stats(device: *mut UWgpuRenderDevice) -> RuntimeResult<RenderDrawStats> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical WGPU DrawStats target"));
    }
    unsafe {
        Ok(RenderDrawStats {
            set_scene_node: ptr::addr_of!((*device).set_scene_node_call_count).read_unaligned(),
            draw_2d_line: ptr::addr_of!((*device).draw2_d_line_call_count).read_unaligned(),
            draw_tile: ptr::addr_of!((*device).draw_tile_call_count).read_unaligned(),
            draw_2d_point: ptr::addr_of!((*device).draw2_d_point_call_count).read_unaligned(),
            draw_triangles: ptr::addr_of!((*device).draw_triangles_call_count).read_unaligned(),
            draw_complex_surface: ptr::addr_of!((*device).draw_complex_surface_call_count).read_unaligned(),
        })
    }
}

/// Reads the last completed WGPU scene frame into Unreal's canonical RGBA pixels.
///
/// # Safety
/// `device` must be a live canonical RenderDevice and belong to `access`.
pub unsafe fn read_pixels(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    destination: &mut [FColor],
) -> RuntimeResult<()> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical RenderDevice ReadPixels target"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<UViewport>() };
        if viewport.is_null() {
            return Err(RuntimeError::new("Canonical RenderDevice has no viewport"));
        }
        let (width, height) = unsafe {
            (
                ptr::addr_of!((*viewport).size_x).read_unaligned(),
                ptr::addr_of!((*viewport).size_y).read_unaligned(),
            )
        };
        if width <= 0 || height <= 0 {
            return Err(RuntimeError::new("Invalid canonical ReadPixels dimensions"));
        }
        let count = usize::try_from(width)
            .ok()
            .and_then(|width| usize::try_from(height).ok().and_then(|height| width.checked_mul(height)))
            .ok_or_else(|| RuntimeError::new("Invalid canonical ReadPixels dimensions"))?;
        if destination.len() != count {
            return Err(RuntimeError::new("Canonical ReadPixels destination size does not match viewport"));
        }
        let owner = runtime(access, device.cast::<UWgpuRenderDevice>())?;
        let mut lease = owner.lease()?;
        let resources = lease.resources();
        let created = resources
            .created
            .as_ref()
            .ok_or_else(|| RuntimeError::new("Canonical WGPU device is unavailable"))?;
        let (pixel_width, pixel_height, pixels) = resources
            .loop_state
            .read_pixels_rgba8(created)
            .ok_or_else(|| RuntimeError::new("Canonical WGPU frame readback is unavailable"))?;
        let source_count = usize::try_from(pixel_width)
            .ok()
            .and_then(|width| usize::try_from(pixel_height).ok().and_then(|height| width.checked_mul(height)))
            .ok_or_else(|| RuntimeError::new("Invalid canonical WGPU readback dimensions"))?;
        if pixel_width == 0
            || pixel_height == 0
            || pixels.len()
                != source_count
                    .checked_mul(4)
                    .ok_or_else(|| RuntimeError::new("Canonical WGPU readback size overflow"))?
        {
            return Err(RuntimeError::new("Canonical WGPU readback dimensions are invalid"));
        }
        let output_width = width as usize;
        let output_height = height as usize;
        for (index, pixel) in destination.iter_mut().enumerate() {
            let output_x = index % output_width;
            let output_y = index / output_width;
            let source_x = (output_x as u64 * u64::from(pixel_width) / output_width as u64) as usize;
            let source_y = (output_y as u64 * u64::from(pixel_height) / output_height as u64) as usize;
            let offset = (source_y * pixel_width as usize + source_x) * 4;
            *pixel = FColor {
                r: pixels[offset],
                g: pixels[offset + 1],
                b: pixels[offset + 2],
                a: pixels[offset + 3],
            };
        }
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, destination);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// Locks the canonical WGPU frame after storing the source flash and clear colors.
///
/// # Safety
/// `device` and all three planes must be live for this call.
pub unsafe fn lock(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    flash_scale: *const hp2_abi::FPlane,
    flash_fog: *const hp2_abi::FPlane,
    screen_clear: *const hp2_abi::FPlane,
) -> RuntimeResult<()> {
    if device.is_null() || flash_scale.is_null() || flash_fog.is_null() || screen_clear.is_null() {
        return Err(RuntimeError::new("Invalid canonical RenderDevice Lock arguments"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        cold_texture_trace::begin_frame();
        let concrete = device.cast::<UWgpuRenderDevice>();
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let scale = unsafe { flash_scale.read_unaligned() };
        let fog = unsafe { flash_fog.read_unaligned() };
        let clear = unsafe { screen_clear.read_unaligned() };
        unsafe {
            ptr::addr_of_mut!((*concrete).current_flash_scale).write_unaligned(scale);
            ptr::addr_of_mut!((*concrete).current_flash_fog).write_unaligned(fog);
        }
        let (width, height) = if viewport.is_null() {
            (1, 1)
        } else {
            unsafe {
                (
                    ptr::addr_of!((*viewport).base.size_x).read_unaligned(),
                    ptr::addr_of!((*viewport).base.size_y).read_unaligned(),
                )
            }
        };
        let mut adapter = policy(access, concrete, viewport, width, height)?;
        adapter.screen_clear = [clear.x, clear.y, clear.z, clear.w];
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Lock)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, flash_scale, flash_fog, screen_clear);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// Unlocks and conditionally presents the current canonical WGPU frame.
///
/// # Safety
/// `device` must be a live canonical RenderDevice.
pub unsafe fn unlock(access: CoreAccess<'_>, device: *mut URenderDevice, blit: bool) -> RuntimeResult<()> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical RenderDevice Unlock target"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let concrete = device.cast::<UWgpuRenderDevice>();
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let mut adapter = policy(access, concrete, viewport, 1, 1)?;
        adapter.blit = blit;
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Unlock)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, blit);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

pub(crate) unsafe fn destroy(access: CoreAccess<'_>, device: *mut URenderDevice) -> RuntimeResult<()> {
    #[cfg(feature = "renderer-wgpu")]
    {
        if device.is_null() {
            return Err(RuntimeError::new("Null canonical RenderDevice"));
        }
        let concrete = device.cast::<UWgpuRenderDevice>();
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let (width, height) = if viewport.is_null() {
            (1, 1)
        } else {
            unsafe {
                (
                    ptr::addr_of!((*viewport).base.size_x).read_unaligned(),
                    ptr::addr_of!((*viewport).base.size_y).read_unaligned(),
                )
            }
        };
        let adapter = policy(access, concrete, viewport, width, height)?;
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Exit)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device);
        Ok(())
    }
}

#[cfg(all(test, feature = "renderer-wgpu", feature = "compiled-script-catalog"))]
/// # Safety
/// The caller retains a canonical device, its viewport with the given dimensions,
/// and every frame/object used by `body` until the real frame readback completes.
pub(crate) unsafe fn contract_offscreen_frame(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    width: u32,
    height: u32,
    body: impl FnOnce() -> RuntimeResult<()>,
) -> RuntimeResult<Vec<u8>> {
    // The caller retains the canonical device/viewport/frame. Release the
    // resource lease before body: bitmap texture callbacks can reenter it.
    let runtime = state(access)?.runtime(device as usize)?;
    let gpu =
        hp2_wgpu::create_device_sync(hp2_wgpu::BackendChoice::Auto, None::<hp2_wgpu::HeadlessSurfaceCreator>)
            .ok_or_else(|| RuntimeError::new("Headless contract GPU device is unavailable"))?;
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("canonical bitmap callback contract"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    {
        let mut lease = runtime.lease()?;
        let resources = lease.resources();
        resources.release_device();
        hp2_wgpu::begin_offscreen_frame(&gpu, &mut resources.loop_state, &target, wgpu::Color::BLACK);
        resources.created = Some(gpu);
    }
    let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
    let adapter = policy(access, device.cast(), viewport, width as i32, height as i32)?;
    hp2_wgpu::driver_policy::DriverPolicyAdapter::invoke(
        &adapter,
        hp2_wgpu::driver_policy::Hp2WgpuDriverLeaf::PublishDevice,
        0,
        0,
        0.,
    )?;
    state(access)?.global_device.set(device);
    let execution = body();
    let finished = unsafe { unlock(access, device, true) };
    execution.and(finished)?;
    let mut lease = runtime.lease()?;
    let created = lease
        .resources()
        .created
        .as_ref()
        .ok_or_else(|| RuntimeError::new("Headless contract device disappeared"))?;
    hp2_wgpu::capture::read_texture_rgba8(created, &target)
        .ok_or_else(|| RuntimeError::new("Headless contract GPU readback failed"))
}

#[cfg(any(feature = "native-window", hp2_browser_host))]
unsafe fn init(
    access: CoreAccess<'_>,
    device: *mut UWgpuRenderDevice,
    viewport: *mut USDLViewport,
    width: i32,
    height: i32,
) -> RuntimeResult<bool> {
    #[cfg(feature = "renderer-wgpu")]
    {
        let adapter = policy(access, device, viewport, width, height)?;
        Ok(with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Init)? != 0)
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device, viewport, width, height);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// Executes inherited `URenderDevice::Exec` commands through Core's typed parser.
pub(crate) unsafe fn exec(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    command: *const u32,
    output: &mut crate::exec_output::ExecOutput<'_>,
) -> RuntimeResult<bool> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical RenderDevice Exec target"));
    }
    let result = unsafe {
        crate::camera_exec::render_dev_exec_with(
            device,
            command,
            |cursor, token| Ok(hp2_core::command::parse_command(cursor.cast(), token.cast()) != 0),
            |value| output(&[if value == 0 { 48 } else { 49 }]),
            |render_device| {
                (*render_device).set_detail_textures(!(*render_device).detail_textures());
                access.save_config(render_device.cast(), CPF_CONFIG, None)
            },
        )
    }?;
    Ok(result != 0)
}
