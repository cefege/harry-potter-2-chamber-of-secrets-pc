//! Canonical draw entry points: scene node, triangles, tiles, lines, points, flash,
//! depth clears, complex surfaces, hit testing and flush.

use super::*;

/// Records a native scene node using the complete shared WGPU scene policy.
///
/// # Safety
/// `frame` must be a live `FSceneNode` belonging to the active viewport.
pub(crate) unsafe fn set_scene_node(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    frame: *mut FSceneNode,
) -> RuntimeResult<()> {
    if device.is_null() || frame.is_null() {
        return Err(RuntimeError::new("Invalid canonical SetSceneNode arguments"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        adapter.call.borrow_mut().frame = frame;
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::SetSceneNode)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device, frame);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}
/// Returns the shared WGPU policy's maximum vertex count.
///
/// # Safety
/// `device` must be a live canonical RenderDevice.
pub(crate) unsafe fn max_vertices(access: CoreAccess<'_>, device: *mut URenderDevice) -> RuntimeResult<i32> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical RenderDevice MaxVertices target"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        i32::try_from(with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::MaxVertices)?)
            .map_err(|_| RuntimeError::new("Canonical WGPU maximum vertex count is invalid"))
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = access;
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// # Safety
/// All native pointers/spans must remain readable for this call.
pub(crate) unsafe fn draw_triangles(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    frame: *mut FSceneNode,
    info: *mut FTextureInfo,
    points: *mut *mut FTransTexture,
    num_points: i32,
    indices: *mut u16,
    num_indices: i32,
    poly_flags: u32,
    _span: *mut c_void,
) -> RuntimeResult<()> {
    if device.is_null() || frame.is_null() || info.is_null() {
        return Err(RuntimeError::new("Invalid canonical DrawTriangles arguments"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        {
            let mut call = adapter.call.borrow_mut();
            call.frame = frame;
            call.info = info;
            call.points = points;
            call.num_points = num_points;
            call.indices = indices;
            call.num_indices = num_indices;
            call.poly_flags = poly_flags;
            call.upload_poly_flags = poly_flags;
            call.indexed = !indices.is_null();
        }
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTriangles)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device, frame, info, points, num_points, indices, num_indices, poly_flags);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// # Safety
/// `frame` and `info` must be valid native objects for this call.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn draw_tile(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    frame: *mut FSceneNode,
    info: *mut FTextureInfo,
    x: f32,
    y: f32,
    xl: f32,
    yl: f32,
    u: f32,
    v: f32,
    ul: f32,
    vl: f32,
    _span: *mut c_void,
    z: f32,
    color: FPlane,
    _fog: FPlane,
    poly_flags: u32,
) -> RuntimeResult<()> {
    if device.is_null() || frame.is_null() || info.is_null() {
        return Err(RuntimeError::new("Invalid canonical DrawTile arguments"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        {
            let mut call = adapter.call.borrow_mut();
            call.frame = frame;
            call.info = info;
            call.poly_flags = poly_flags;
            call.upload_poly_flags = poly_flags;
            call.tile = [x, y, xl, yl, u, v, ul, vl, z];
            call.color = [color.x, color.y, color.z, color.w];
        }
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTile)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device, frame, info, x, y, xl, yl, u, v, ul, vl, z, color, poly_flags);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// Uploads a locked canonical texture through the shared WGPU upload policy.
///
/// # Safety
/// `device` and `info` must be live records, with mip and palette pointers
/// borrowed from a successful texture lock for the duration of this call.
pub(crate) unsafe fn precache_texture(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    info: *mut FTextureInfo,
    poly_flags: u32,
) -> RuntimeResult<()> {
    if device.is_null() || info.is_null() {
        return Err(RuntimeError::new("Invalid canonical PrecacheTexture arguments"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        adapter.call.borrow_mut().info = info;
        adapter.call.borrow_mut().upload_poly_flags = poly_flags;
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::UploadTexture)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device, info, poly_flags);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// # Safety
/// `frame` must be a live native scene node.
pub(crate) unsafe fn draw_2d_line(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    frame: *mut FSceneNode,
    color: FPlane,
    line_flags: u32,
    p1: hp2_abi::FVector,
    p2: hp2_abi::FVector,
) -> RuntimeResult<()> {
    if device.is_null() || frame.is_null() {
        return Err(RuntimeError::new("Invalid canonical Draw2DLine arguments"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        {
            let mut call = adapter.call.borrow_mut();
            call.frame = frame;
            call.line_flags = line_flags;
            call.color = [color.x, color.y, color.z, color.w];
            call.p1 = [p1.x, p1.y, p1.z];
            call.p2 = [p2.x, p2.y, p2.z];
        }
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Draw2DLine)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device, frame, color, line_flags, p1, p2);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// # Safety
/// `frame` must be a live native scene node.
#[cfg(feature = "renderer-wgpu")]
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn draw_2d_point(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    frame: *mut FSceneNode,
    color: FPlane,
    line_flags: u32,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    z: f32,
) -> RuntimeResult<()> {
    if device.is_null() || frame.is_null() {
        return Err(RuntimeError::new("Invalid canonical Draw2DPoint arguments"));
    }
    let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
    let adapter = policy(access, device.cast(), viewport, 1, 1)?;
    {
        let mut call = adapter.call.borrow_mut();
        call.frame = frame;
        call.line_flags = line_flags;
        call.color = [color.x, color.y, color.z, color.w];
        call.tile = [x1, y1, x2, y2, z, 0.0, 0.0, 0.0, 0.0];
    }
    with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Draw2DPoint)?;
    Ok(())
}

/// Transforms, clips, and submits the source render-device 3D line plan.
///
/// # Safety
/// `device`, `frame`, its viewport, and viewport actor must be live records.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn draw_3d_line(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    frame: *mut FSceneNode,
    color: FPlane,
    line_flags: u32,
    p1: hp2_abi::FVector,
    p2: hp2_abi::FVector,
) -> RuntimeResult<()> {
    if device.is_null() || frame.is_null() {
        return Err(RuntimeError::new("Invalid canonical Draw3DLine arguments"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let plan = unsafe { crate::camera::plan_3d_line(frame, line_flags, p1, p2) };
        match plan.kind {
            1 => unsafe { draw_2d_line(access, device, frame, color, plan.flags, plan.p1, plan.p2) },
            2 => unsafe {
                draw_2d_point(
                    access, device, frame, color, plan.flags, plan.p1.x, plan.p1.y, plan.p2.x, plan.p2.y,
                    plan.p1.z,
                )
            },
            _ => Ok(()),
        }
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device, frame, color, line_flags, p1, p2);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

pub(crate) unsafe fn end_flash(access: CoreAccess<'_>, device: *mut URenderDevice) -> RuntimeResult<()> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical EndFlash device"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        with_policy(
            policy(access, device.cast(), viewport, 1, 1)?,
            hp2_wgpu::driver_policy::Hp2WgpuDriverAction::EndFlash,
        )?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

pub(crate) unsafe fn clear_z(access: CoreAccess<'_>, device: *mut URenderDevice) -> RuntimeResult<()> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical ClearZ device"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        with_policy(
            policy(access, device.cast(), viewport, 1, 1)?,
            hp2_wgpu::driver_policy::Hp2WgpuDriverAction::ClearZ,
        )?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// Clears depth on the source global device, not necessarily the Canvas viewport's device.
///
/// # Safety
/// The global device is null or a live canonical record published by viewport initialization.
pub(crate) unsafe fn global_clear_z(access: CoreAccess<'_>) -> RuntimeResult<()> {
    let device = state(access)?.global_device.get();
    unsafe { clear_z(access, device) }
}

/// # Safety
/// `frame`, `surface`, and `facet` must remain valid for the duration of the call.
pub(crate) unsafe fn draw_complex_surface(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    frame: *mut FSceneNode,
    surface: *mut FSurfaceInfo,
    facet: *mut FSurfaceFacet,
    poly_flags: u32,
    c_alpha: u8,
) -> RuntimeResult<()> {
    if device.is_null() || frame.is_null() || surface.is_null() || facet.is_null() {
        return Err(RuntimeError::new("Invalid canonical DrawComplexSurface arguments"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        {
            let mut call = adapter.call.borrow_mut();
            call.frame = frame;
            call.surface = surface;
            call.facet = facet;
            call.poly_flags = poly_flags;
            call.c_alpha = c_alpha;
        }
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawComplexSurface)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, device, frame, surface, facet, poly_flags, c_alpha);
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}
/// The WGPU driver intentionally ignores hit payloads, matching
/// `UWgpuRenderDevice::PushHit` in WgpuDrv.cpp. Viewport hit-size ownership
/// remains in Core's caller; this is only the typed SDK-provider boundary.
///
/// # Safety
/// `device` is a live canonical WGPU render device. The provider does not
/// inspect `hit`, preserving the source-empty SDK behavior without fabricating
/// an `HHitProxy` vtable.
pub(crate) unsafe fn push_hit(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    _hit: *const c_void,
    _size: i32,
) -> RuntimeResult<()> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical PushHit render device"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let _ = runtime(access, device.cast())?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = access;
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// `UWgpuRenderDevice::PopHit` is source-empty; viewport hit-size ownership
/// remains in Core's caller.
///
/// # Safety
/// `device` is a live canonical WGPU render device.
pub(crate) unsafe fn pop_hit(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    _size: i32,
    _force: bool,
) -> RuntimeResult<()> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical PopHit render device"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let _ = runtime(access, device.cast())?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = access;
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}

/// Flushes queued render work/cache state for the canonical RenderDevice.
///
/// # Safety
/// `device` must be a live canonical RenderDevice record.
pub(crate) unsafe fn flush(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    _allow_precache: bool,
) -> RuntimeResult<()> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical RenderDevice"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let concrete = device.cast::<UWgpuRenderDevice>();
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, concrete, viewport, 1, 1)?;
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Flush)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = access;
        Err(RuntimeError::new("Canonical WGPU renderer provider is disabled"))
    }
}
