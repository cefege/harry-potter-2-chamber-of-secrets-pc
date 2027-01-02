//! Live graphics settings: world scale, MSAA, anisotropy, quality toggles, draw
//! distance, bloom, vsync and the scaled-world scope.

use super::*;

/// Change the live world scale only after its GPU attachments validate.
#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn set_global_world_scale(access: CoreAccess<'_>, percent: u8) -> RuntimeResult<()> {
    let owner = state(access)?;
    let device = owner.global_device.get();
    if device.is_null() {
        return Err(RuntimeError::new("No active render device"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    let created = resources.created.as_ref().ok_or_else(|| RuntimeError::new("No active GPU device"))?;
    resources.loop_state.set_world_scale(created, percent).map_err(|e| RuntimeError::new(&e))?;
    // The reflected configuration property uses a 0..1 float, not percent.
    // Publish it only after GPU target preflight has succeeded.
    unsafe {
        ptr::addr_of_mut!((*device.cast::<UWgpuRenderDevice>()).render_scale)
            .write_unaligned(f32::from(percent) / 100.0);
    }
    Ok(())
}

/// Snapshot both GPU state and reflected values before a settings transaction.
/// They can differ, for example when a persisted value has not yet been applied.
#[cfg(feature = "renderer-wgpu")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct LiveGraphicsSnapshot {
    device_id: usize,
    generation: u64,
    pub msaa: i32,
    /// A world scope has run since this renderer was created.
    pub msaa_observed: bool,
    /// The most recent world scope could not safely use MSAA.
    pub msaa_unavailable: bool,
    pub anisotropy: u16,
    pub vsync_mode: Option<u8>,
    pub requested_msaa: i32,
    pub requested_anisotropy: u16,
    pub requested_vsync: u8,
    pub requested_scale: u8,
    pub effective_scale: u8,
    pub startup_msaa_fallback: bool,
    pub startup_anisotropy_fallback: bool,
    pub startup_vsync_fallback: bool,
    #[cfg_attr(
        not(all(test, feature = "compiled-script-catalog")),
        expect(
            dead_code,
            reason = "the snapshot records the startup render-scale fallback; only the catalog-backed graphics tests read it"
        )
    )]
    pub startup_scale_fallback: bool,
    pub reflected_use_aa: i32,
    pub reflected_samples: i32,
    pub reflected_anisotropy: f32,
    pub reflected_vsync: u8,
}

#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn global_live_graphics_snapshot(
    access: CoreAccess<'_>,
) -> RuntimeResult<LiveGraphicsSnapshot> {
    let owner = state(access)?;
    let device = owner.global_device.get().cast::<UWgpuRenderDevice>();
    if device.is_null() {
        return Err(RuntimeError::new("No active render device"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    if !resources.persisted_graphics_loaded {
        return Err(RuntimeError::new("Persisted graphics settings are not applied"));
    }
    let renderer = &resources.loop_state;
    Ok(LiveGraphicsSnapshot {
        device_id: device as usize,
        generation: resources.generation,
        msaa: renderer.msaa(),
        msaa_observed: renderer.msaa_observed(),
        msaa_unavailable: renderer.msaa_unavailable(),
        anisotropy: renderer.anisotropy_live(),
        vsync_mode: renderer.vsync_mode_live(),
        requested_msaa: resources.persisted_graphics.map_or(renderer.msaa(), |v| v.msaa),
        requested_anisotropy: resources
            .persisted_graphics
            .map_or(renderer.anisotropy_live(), |v| v.anisotropy),
        requested_vsync: resources.persisted_graphics.map_or(1, |v| v.vsync),
        requested_scale: resources.startup_requested_scale.unwrap_or(renderer.world_scale()),
        effective_scale: renderer.world_scale(),
        startup_msaa_fallback: resources.startup_warnings.msaa.is_some(),
        startup_anisotropy_fallback: resources.startup_warnings.anisotropy.is_some(),
        startup_vsync_fallback: resources.startup_warnings.vsync.is_some(),
        startup_scale_fallback: resources.startup_warnings.scale.is_some(),
        reflected_use_aa: unsafe { ptr::addr_of!((*device).use_aa).read_unaligned() },
        reflected_samples: unsafe { ptr::addr_of!((*device).num_aa_samples).read_unaligned() },
        reflected_anisotropy: unsafe { ptr::addr_of!((*device).max_anisotropy).read_unaligned() },
        reflected_vsync: unsafe { ptr::addr_of!((*device).use_v_sync).read_unaligned() },
    })
}

/// Applies one live value and publishes its reflected property only on success.
/// The settings owner must persist afterward and roll back on persistence failure.
#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn set_global_msaa(access: CoreAccess<'_>, setting: i32) -> RuntimeResult<()> {
    let owner = state(access)?;
    let device = owner.global_device.get().cast::<UWgpuRenderDevice>();
    if device.is_null() {
        return Err(RuntimeError::new("No active render device"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    if !resources.persisted_graphics_loaded {
        return Err(RuntimeError::new("Persisted graphics settings are not applied"));
    }
    let created = resources.created.as_ref().ok_or_else(|| RuntimeError::new("No active GPU device"))?;
    resources.loop_state.set_msaa(created, setting).map_err(|e| RuntimeError::new(&e))?;
    unsafe {
        let old = ptr::addr_of!((*device).use_aa).read_unaligned();
        ptr::addr_of_mut!((*device).use_aa).write_unaligned((old & !1) | i32::from(setting != 0));
        ptr::addr_of_mut!((*device).num_aa_samples).write_unaligned(setting);
    }
    Ok(())
}

#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn set_global_anisotropy(access: CoreAccess<'_>, setting: u16) -> RuntimeResult<()> {
    let owner = state(access)?;
    let device = owner.global_device.get().cast::<UWgpuRenderDevice>();
    if device.is_null() {
        return Err(RuntimeError::new("No active render device"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    if !resources.persisted_graphics_loaded {
        return Err(RuntimeError::new("Persisted graphics settings are not applied"));
    }
    let created = resources.created.as_ref().ok_or_else(|| RuntimeError::new("No active GPU device"))?;
    resources.loop_state.set_anisotropy_live(created, setting).map_err(|e| RuntimeError::new(&e))?;
    unsafe {
        ptr::addr_of_mut!((*device).max_anisotropy).write_unaligned(f32::from(setting));
    }
    Ok(())
}

/// Optional image-quality features in `[WgpuDrv.WgpuRenderDevice]`, in Video-page order.
pub(crate) const QUALITY_KEYS: [&str; QUALITY_COUNT] = [
    "Mipmaps",
    "AlphaToCoverage",
    "SmoothLightmaps",
    "Bloom",
    "AmbientOcclusion",
    "ColorGrading",
    "Sharpen",
    "FXAA",
    "HighDetailModels",
    "HDR",
    "DistanceFog",
];
pub(crate) const QUALITY_COUNT: usize = 11;
/// The original three and volumetric fog default on; added effects default off.
const QUALITY_DEFAULTS: [bool; QUALITY_COUNT] =
    [true, true, true, false, false, false, false, false, false, false, true];
pub(crate) const QUALITY_SECTION: &str = "WgpuDrv.WgpuRenderDevice";

pub(super) static DRAW_DISTANCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Returns the persisted far-plane choice; unknown values retain the original.
pub(crate) fn draw_distance(access: CoreAccess<'_>) -> u8 {
    let units = |t: &str| t.chars().map(u32::from).collect::<Vec<_>>();
    let value = access.config_get_units(&units(QUALITY_SECTION), &units("DrawDistance")).ok().flatten();
    let text: String =
        value.unwrap_or_default().into_iter().take_while(|&c| c != 0).filter_map(char::from_u32).collect();
    match text.trim().to_ascii_lowercase().as_str() {
        "2x" => 1,
        "4x" => 2,
        _ => 0,
    }
}

/// Persists and applies the perspective far-plane choice at the next scene.
pub(crate) fn set_draw_distance(access: CoreAccess<'_>, index: u8) -> RuntimeResult<()> {
    let index = index.min(2);
    let value = ["Original", "2x", "4x"][index as usize];
    let units = |t: &str| t.chars().map(u32::from).collect::<Vec<_>>();
    access.config_update_system_staged(&[(units(QUALITY_SECTION), units("DrawDistance"), units(value))])?;
    DRAW_DISTANCE.store(index, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Reads every quality key; a missing key takes its default, "false"/"off"/"0" mean off.
pub(crate) fn quality_settings(access: CoreAccess<'_>) -> [bool; QUALITY_COUNT] {
    let units = |t: &str| t.chars().map(u32::from).collect::<Vec<_>>();
    std::array::from_fn(|i| {
        access
            .config_get_units(&units(QUALITY_SECTION), &units(QUALITY_KEYS[i]))
            .ok()
            .flatten()
            .map(|v| v.iter().take_while(|&&c| c != 0).filter_map(|&c| char::from_u32(c)).collect::<String>())
            .map_or(QUALITY_DEFAULTS[i], |v| {
                !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "off" | "0")
            })
    })
}

/// Returns the saved bloom contribution as an integer percentage.
pub(crate) fn bloom_strength(access: CoreAccess<'_>) -> u8 {
    let units = |t: &str| t.chars().map(u32::from).collect::<Vec<_>>();
    let value = access.config_get_units(&units(QUALITY_SECTION), &units("BloomStrength")).ok().flatten();
    let text: String = value
        .unwrap_or_default()
        .into_iter()
        .take_while(|&c| c != 0)
        .map(|c| char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    let text = text.trim();
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return 100;
    }
    if negative {
        return 0;
    }
    digits.bytes().fold(0u8, |value, digit| value.saturating_mul(10).saturating_add(digit - b'0').min(100))
}

/// Persist before publishing to the existing world-post state.
pub(crate) unsafe fn set_bloom_strength(access: CoreAccess<'_>, strength: u8) -> RuntimeResult<()> {
    #[cfg(feature = "renderer-wgpu")]
    {
        let owner = state(access)?;
        let device = owner.global_device.get();
        if device.is_null() {
            return Err(RuntimeError::new("No active render device"));
        }
        let runtime = owner.runtime(device as usize)?;
        let mut lease = runtime.lease()?;
        let resources = lease.resources();
        if !resources.persisted_graphics_loaded {
            return Err(RuntimeError::new("Persisted graphics settings are not applied"));
        }
        if resources.created.is_none() {
            return Err(RuntimeError::new("No active GPU device"));
        }
        let mut post = resources.loop_state.world_post();
        let strength = strength.min(100);
        let units = |t: &str| t.chars().map(u32::from).collect::<Vec<_>>();
        access.config_update_system_staged(&[(
            units(QUALITY_SECTION),
            units("BloomStrength"),
            units(&strength.to_string()),
        )])?;
        post.bloom_strength = strength;
        resources.loop_state.set_world_post(post);
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, strength);
        Err(RuntimeError::new("No active GPU device"))
    }
}

#[cfg(feature = "renderer-wgpu")]
pub(super) fn wgpu_quality(q: [bool; QUALITY_COUNT], bloom_strength: u8) -> hp2_wgpu::Quality {
    hp2_wgpu::Quality {
        mipmaps: q[0],
        alpha_to_coverage: q[1],
        smooth_lightmaps: q[2],
        post: hp2_wgpu::draw::WorldPost {
            bloom: q[3],
            bloom_strength,
            ambient_occlusion: q[4],
            color_grading: q[5],
            sharpen: q[6],
            fxaa: q[7],
        },
        hdr: q[9],
    }
}

/// Applies settings that live outside the GPU renderer (mesh detail).
#[cfg(feature = "renderer-wgpu")]
pub(super) unsafe fn apply_engine_quality(device: *mut UWgpuRenderDevice, q: [bool; QUALITY_COUNT]) {
    crate::render_owner::set_high_detail_models(q[8]);
    // The world traversal only collects volumetric lights when both capabilities
    // are set. WGPU's complex and Gouraud shaders already consume their fog.
    unsafe {
        ptr::addr_of_mut!((*device).base.supports_fog_maps).write_unaligned(u32::from(q[10]));
        let flags = device.cast::<u8>().add(URenderDevice::VOLUMETRIC_LIGHTING_BIT / 8);
        let mask = 1 << (URenderDevice::VOLUMETRIC_LIGHTING_BIT % 8);
        let previous = flags.read();
        flags.write(if q[10] { previous | mask } else { previous & !mask });
    }
}

/// Applies the quality features to the running renderer (textures and pipelines rebuild on demand).
#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn set_global_quality(
    access: CoreAccess<'_>,
    quality: [bool; QUALITY_COUNT],
) -> RuntimeResult<()> {
    let owner = state(access)?;
    let device = owner.global_device.get().cast::<UWgpuRenderDevice>();
    if device.is_null() {
        return Err(RuntimeError::new("No active render device"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    let strength = resources.loop_state.world_post().bloom_strength;
    resources.loop_state.set_quality(wgpu_quality(quality, strength));
    unsafe {
        apply_engine_quality(device, quality);
    }
    Ok(())
}

#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn set_global_vsync_mode(access: CoreAccess<'_>, setting: u8) -> RuntimeResult<()> {
    let owner = state(access)?;
    let device = owner.global_device.get().cast::<UWgpuRenderDevice>();
    if device.is_null() {
        return Err(RuntimeError::new("No active render device"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    if !resources.persisted_graphics_loaded {
        return Err(RuntimeError::new("Persisted graphics settings are not applied"));
    }
    let created = resources.created.as_ref().ok_or_else(|| RuntimeError::new("No active GPU device"))?;
    resources.loop_state.set_vsync_mode_live(created, setting).map_err(|e| RuntimeError::new(&e))?;
    unsafe {
        ptr::addr_of_mut!((*device).use_v_sync).write_unaligned(setting);
    }
    Ok(())
}

/// Roll back one field after persistence fails. A device replacement invalidates
/// the snapshot; do not write reflected fields on the replacement device.
#[cfg(feature = "renderer-wgpu")]
unsafe fn live_graphics_snapshot_device(
    access: CoreAccess<'_>,
    snapshot: LiveGraphicsSnapshot,
) -> RuntimeResult<*mut UWgpuRenderDevice> {
    let owner = state(access)?;
    let device = owner.global_device.get().cast::<UWgpuRenderDevice>();
    if device.is_null() || device as usize != snapshot.device_id {
        return Err(RuntimeError::new("Render device changed during graphics transaction"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    if lease.resources().generation != snapshot.generation {
        return Err(RuntimeError::new("Render device changed during graphics transaction"));
    }
    Ok(device)
}

#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn restore_global_msaa(
    access: CoreAccess<'_>,
    snapshot: LiveGraphicsSnapshot,
) -> RuntimeResult<()> {
    let device = unsafe { live_graphics_snapshot_device(access, snapshot)? };
    unsafe {
        set_global_msaa(access, snapshot.msaa)?;
    }
    unsafe {
        ptr::addr_of_mut!((*device).use_aa).write_unaligned(snapshot.reflected_use_aa);
        ptr::addr_of_mut!((*device).num_aa_samples).write_unaligned(snapshot.reflected_samples);
    }
    Ok(())
}

#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn restore_global_anisotropy(
    access: CoreAccess<'_>,
    snapshot: LiveGraphicsSnapshot,
) -> RuntimeResult<()> {
    let device = unsafe { live_graphics_snapshot_device(access, snapshot)? };
    let owner = state(access)?;
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    let created = resources.created.as_ref().ok_or_else(|| RuntimeError::new("No active GPU device"))?;
    resources
        .loop_state
        .restore_anisotropy_live(created, snapshot.anisotropy)
        .map_err(|e| RuntimeError::new(&e))?;
    unsafe {
        ptr::addr_of_mut!((*device).max_anisotropy).write_unaligned(snapshot.reflected_anisotropy);
    }
    Ok(())
}

#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn restore_global_vsync(
    access: CoreAccess<'_>,
    snapshot: LiveGraphicsSnapshot,
) -> RuntimeResult<()> {
    let device = unsafe { live_graphics_snapshot_device(access, snapshot)? };
    let mode =
        snapshot.vsync_mode.ok_or_else(|| RuntimeError::new("Previous surface present mode is unknown"))?;
    unsafe {
        set_global_vsync_mode(access, mode)?;
    }
    unsafe {
        ptr::addr_of_mut!((*device).use_v_sync).write_unaligned(snapshot.reflected_vsync);
    }
    Ok(())
}

/// Called only after the matching live change has been persisted successfully.
/// Kind: 0=MSAA, 1=anisotropy, 2=VSync, 3=world scale.
#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn commit_global_graphics_preference(
    access: CoreAccess<'_>,
    kind: u8,
) -> RuntimeResult<()> {
    let owner = state(access)?;
    let device = owner.global_device.get().cast::<UWgpuRenderDevice>();
    if device.is_null() {
        return Err(RuntimeError::new("No active render device"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    match kind {
        0 => {
            if let Some(prefs) = resources.persisted_graphics.as_mut() {
                prefs.msaa = resources.loop_state.msaa();
            }
            resources.startup_warnings.msaa = None;
        }
        1 => {
            if let Some(prefs) = resources.persisted_graphics.as_mut() {
                prefs.anisotropy = resources.loop_state.anisotropy_live();
            }
            resources.startup_warnings.anisotropy = None;
        }
        2 => {
            if let Some(prefs) = resources.persisted_graphics.as_mut() {
                prefs.vsync = unsafe { ptr::addr_of!((*device).use_v_sync).read_unaligned() };
            }
            resources.startup_warnings.vsync = None;
        }
        3 => {
            resources.startup_requested_scale = Some(resources.loop_state.world_scale());
            resources.startup_warnings.scale = None;
        }
        _ => return Err(RuntimeError::new("Invalid graphics preference kind")),
    }
    Ok(())
}

/// True when the last world scope could not apply the requested scale because
/// prior full-resolution color draws require an unsupported composition.
/// The UI should present this as a temporary unavailable state, not as a
/// successful change to the effective scale.
#[cfg(feature = "renderer-wgpu")]
pub(crate) unsafe fn world_scale_unavailable(access: CoreAccess<'_>) -> RuntimeResult<bool> {
    let owner = state(access)?;
    let device = owner.global_device.get();
    if device.is_null() {
        return Err(RuntimeError::new("No active render device"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    Ok(resources.loop_state.world_scale_unavailable() || resources.startup_warnings.scale.is_some())
}

#[cfg(feature = "renderer-wgpu")]
unsafe fn scaled_world_scope_action(access: CoreAccess<'_>, begin: bool) -> RuntimeResult<()> {
    let owner = state(access)?;
    let device = owner.global_device.get();
    if device.is_null() {
        return Err(RuntimeError::new("No active render device"));
    }
    let runtime = owner.runtime(device as usize)?;
    let mut lease = runtime.lease()?;
    let resources = lease.resources();
    let created = resources.created.as_ref().ok_or_else(|| RuntimeError::new("No active GPU device"))?;
    if begin {
        resources.loop_state.begin_scaled_world(created).map(|_| ())
    } else {
        resources.loop_state.end_scaled_world(created)
    }
    .map_err(|e| RuntimeError::new(&e))
}

pub(crate) unsafe fn begin_scaled_world(access: CoreAccess<'_>) -> RuntimeResult<()> {
    #[cfg(feature = "renderer-wgpu")]
    {
        unsafe { scaled_world_scope_action(access, true) }
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = access;
        Ok(())
    }
}

pub(crate) unsafe fn end_scaled_world(access: CoreAccess<'_>) -> RuntimeResult<()> {
    #[cfg(feature = "renderer-wgpu")]
    {
        unsafe { scaled_world_scope_action(access, false) }
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = access;
        Ok(())
    }
}
