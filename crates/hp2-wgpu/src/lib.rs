//! Rust renderer and complete `UWgpuRenderDevice` execution policy.
//!
//! [`driver_policy`] owns native-driver ordering, live callback state reads,
//! texture upload/cache decisions, scene and geometry submission, presentation
//! accounting, and native-text orchestration. The C++ package retains typed
//! engine/SDK leaves, native object storage, lexical guards, and exception scopes.
//!
//! This crate owns wgpu devices/surfaces, WGSL pipelines, texture conversion and
//! storage, draw submission, captures, and native-text atlases. The `renderer-wgpu`
//! feature exposes these through `hp2-ffi` to the sole `WgpuDrv.WgpuRenderDevice`.
//! Backend and shader contracts are documented beside their implementations.
//!
//! GPU acceptance and data-profile limits are recorded in
//! `Docs/BEHAVIOR_MATRIX.md`. Owned render-target captures do not establish
//! foreground presentation; an occluded surface must remain reported as such.

pub mod capture;
pub mod draw;
pub mod driver_policy;
mod gpu_timing;
pub mod mipmaps;
pub mod msaa;
pub mod native_text;
pub mod text_atlas;
pub mod texture;
pub mod world_scale;

mod cold_trace;
mod frame;
mod queue;
mod render_loop;
mod scene_frame;
mod surface;

#[cfg(test)]
use frame::{begin_capture_only_frame, capture_presented_frame};
pub use frame::{
    begin_offscreen_frame, lock_capture_only_frame_rgba, lock_frame, lock_frame_rgba, unlock_frame,
};
use frame::{depth_clear_attachment, dispatch_batches};
pub use scene_frame::{FrameUniforms, SceneFrame, compute_frame_uniforms, draw_2d_line_screen_to_coords};
use scene_frame::{Z_FAR_NORMAL, Z_FAR_WIREFRAME, resolve_point_z, scene_rfx2_rfy2};
use surface::configure_surface_checked;
pub use surface::{
    Quality, aspect_fit, configure_surface, configure_surface_for_vsync, configure_surface_for_vsync_strict,
    hdr_surface, resolve_present_mode, surface_color_format,
};

fn texture_input_fingerprint<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> u64 {
    parts
        .into_iter()
        .flatten()
        .fold(0xcbf29ce484222325_u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3))
}

fn texture_input_hex<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    use std::fmt::Write;
    let mut hex = String::new();
    for byte in parts.into_iter().flatten() {
        write!(&mut hex, "{byte:02x}").expect("writing to a string cannot fail");
    }
    hex
}

/// Backend selection, matching the plan's `[WgpuDrv.WgpuRenderDevice]
/// Backend=Auto|Metal|Vulkan|Dx12|Gl` ini key -- `from_ffi_discriminant`
/// is this enum's C++ side: `WgpuDrv.cpp`'s `StaticConstructor`
/// registers a `UEnum` with members in exactly this order (`Auto`,
/// `Metal`, `Vulkan`, `Dx12`, `Gl`), and UE1's `UByteProperty` stores an
/// enum-backed config property as the member's plain index -- `Backend`
/// (the C++ `BYTE` field) is 0 for `Auto`, 1 for `Metal`, and so on by
/// construction, not a value this crate invents a mapping for
/// independently of what the UE1 side actually does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendChoice {
    Auto,
    Metal,
    Vulkan,
    Dx12,
    Gl,
}

impl BackendChoice {
    /// Matches the plan's own "Device creation" bullet exactly:
    /// `wgpu::Instance with Backends::from_env().unwrap_or(Backends::
    /// PRIMARY | Backends::GL)`. Only the `Auto` case consults the
    /// `WGPU_BACKEND` environment variable (confirmed real, reads that
    /// exact variable: `wgpu-types-30.0.1/src/backend.rs`'s own
    /// `Backends::from_env`) -- the explicit `Metal`/`Vulkan`/`Dx12`/
    /// `Gl` choices are themselves the plan's ini-key-driven way to
    /// pin one backend ("the ini key ... restricts the backend set",
    /// the plan's own next sentence), and letting an environment
    /// variable silently override an explicit ini choice would defeat
    /// that restriction's whole purpose -- `WGPU_BACKEND` is a
    /// developer/CI override for the *default* case only, not a
    /// universal one.
    fn to_wgpu(self) -> wgpu::Backends {
        match self {
            BackendChoice::Auto => {
                wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY | wgpu::Backends::GL)
            }
            BackendChoice::Metal => wgpu::Backends::METAL,
            BackendChoice::Vulkan => wgpu::Backends::VULKAN,
            BackendChoice::Dx12 => wgpu::Backends::DX12,
            BackendChoice::Gl => wgpu::Backends::GL,
        }
    }

    /// `WgpuDrv.cpp`'s real `UEnum` member order (see this type's own
    /// doc). Values outside 0..=4 (a config file hand-edited to an
    /// invalid value, or a stale ini from a future version with more
    /// members) fall back to `Auto` rather than panicking across FFI --
    /// logged by the caller (`hp2_rs_wgpu_create`), not silently here,
    /// so the real invalid value reaches the log, not just "it fell
    /// back to Auto".
    pub fn from_ffi_discriminant(value: u32) -> Option<Self> {
        match value {
            0 => Some(BackendChoice::Auto),
            1 => Some(BackendChoice::Metal),
            2 => Some(BackendChoice::Vulkan),
            3 => Some(BackendChoice::Dx12),
            4 => Some(BackendChoice::Gl),
            _ => None,
        }
    }
}

/// Human-readable backend name for the `WgpuDrv: adapter "<name>"
/// backend <X>` log line the plan specifies (`Phase 3.2`'s "Device
/// creation" bullet), matching the plan's own `Metal|Vulkan|Dx12|Gl|
/// BrowserWebGpu` vocabulary exactly.
pub fn backend_name(backend: wgpu::Backend) -> &'static str {
    match backend {
        wgpu::Backend::Metal => "Metal",
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Dx12 => "Dx12",
        wgpu::Backend::Gl => "Gl",
        wgpu::Backend::BrowserWebGpu => "BrowserWebGpu",
        wgpu::Backend::Noop => "Noop",
    }
}

/// Shared `Instance` construction: the chosen backend set. Used both
/// for headless adapter/device creation (`request_adapter_sync`/
/// `create_device_sync` below) and, on macOS, for window-surface
/// creation (`macos::create_surface_from_ns_view`) -- the same
/// `Instance` must be shared between the two for `request_adapter`'s
/// `compatible_surface` check to mean anything once that integration
/// lands (not yet; see this module's own doc for what's still open).
/// Public so callers needing that integration can construct one
/// instance and pass it to both halves themselves.
pub fn build_instance(choice: BackendChoice) -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: choice.to_wgpu(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    })
}

/// Function-pointer shorthand for the "no surface" case when calling
/// `create_device_sync` headlessly -- `None::<HeadlessSurfaceCreator>`
/// instead of spelling out the full closure bound every call site
/// needs (clippy's `type_complexity` lint flagged the inline version).
pub type HeadlessSurfaceCreator =
    fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError>;

/// Shared adapter request: `PowerPreference::HighPerformance`.
/// `compatible_surface` must come from the *same* `Instance` passed
/// here -- wgpu's adapter/surface compatibility is instance-scoped,
/// so a surface built from a different `Instance` would make this
/// check meaningless (a real defect an earlier version of this
/// module had: `create_device_sync` built and dropped its own
/// throwaway `Instance` internally, and the standalone surface-
/// creation test function built a second, unrelated one -- neither
/// could ever have been wired together correctly without this
/// rework, caught on review before anything downstream depended on
/// it).
#[cfg(not(windows))]
async fn request_adapter(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'_>>,
) -> Option<wgpu::Adapter> {
    instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface,
            ..Default::default()
        })
        .await
        .ok()
}

/// Windows picks explicitly: wgpu ranks adapters only by device type, so OpenGL on the
/// Direct3D 12 software rasterizer ("Other") would beat WARP ("Cpu"), and nothing keeps a
/// hardware GPU's Direct3D 12 adapter ahead of its Vulkan one. Every adapter the instance
/// offers is listed on stderr (`<HP2_GPU_ADAPTER>`), and the best surface-compatible one
/// by [`windows_adapter_rank`] is used; ties keep wgpu's (high-performance first) order.
#[cfg(windows)]
async fn request_adapter(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'_>>,
) -> Option<wgpu::Adapter> {
    let mut best: Option<(AdapterRank, wgpu::Adapter)> = None;
    for adapter in instance.enumerate_adapters(wgpu::Backends::all()).await {
        let info = adapter.get_info();
        let usable = compatible_surface.is_none_or(|surface| adapter.is_surface_supported(surface));
        let rank = windows_adapter_rank(&info.name, info.vendor, info.device, info.device_type, info.backend);
        eprintln!(
            "<HP2_GPU_ADAPTER> candidate name=\"{}\" backend={} type={:?} software={} surface={}",
            info.name,
            backend_name(info.backend),
            info.device_type,
            u8::from(rank.software),
            u8::from(usable),
        );
        if usable && best.as_ref().is_none_or(|(best_rank, _)| rank < *best_rank) {
            best = Some((rank, adapter));
        }
    }
    let (_, adapter) = best?;
    let info = adapter.get_info();
    eprintln!(
        "<HP2_GPU_ADAPTER> selected name=\"{}\" backend={} type={:?}",
        info.name,
        backend_name(info.backend),
        info.device_type
    );
    Some(adapter)
}

/// Sort key for [`windows_adapter_rank`]; smaller is preferred. Fields compare in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AdapterRank {
    /// Software rasterizers (WARP, llvmpipe, SwiftShader, ...) only after every hardware GPU.
    pub software: bool,
    /// Discrete, integrated, virtual, other, CPU (0 for every software renderer).
    pub device_type: u8,
    /// Direct3D 12, Vulkan, OpenGL, anything else.
    pub backend: u8,
}

/// The Windows adapter preference: a hardware GPU before any software renderer; among
/// those, discrete before integrated before virtual; for one device, Direct3D 12 before
/// Vulkan before OpenGL. WARP and OpenGL-over-WARP remain the last resort, so a machine
/// without a usable GPU driver still starts.
pub fn windows_adapter_rank(
    name: &str,
    vendor: u32,
    device: u32,
    device_type: wgpu::DeviceType,
    backend: wgpu::Backend,
) -> AdapterRank {
    // PCI IDs of the Microsoft Basic Render Driver (WARP).
    const MICROSOFT: u32 = 0x1414;
    const WARP: u32 = 0x008C;
    const SOFTWARE_NAMES: [&str; 5] =
        ["basic render driver", "llvmpipe", "lavapipe", "softpipe", "swiftshader"];
    let lower = name.to_ascii_lowercase();
    let software = device_type == wgpu::DeviceType::Cpu
        || (vendor == MICROSOFT && device == WARP)
        || SOFTWARE_NAMES.iter().any(|software| lower.contains(software));
    // Software renderers report assorted types (WARP is "Cpu", OpenGL over WARP "Other");
    // among them only the backend matters.
    let device_type = match device_type {
        _ if software => 0,
        wgpu::DeviceType::DiscreteGpu => 0,
        wgpu::DeviceType::IntegratedGpu => 1,
        wgpu::DeviceType::VirtualGpu => 2,
        wgpu::DeviceType::Other => 3,
        wgpu::DeviceType::Cpu => 4,
    };
    let backend = match backend {
        wgpu::Backend::Dx12 => 0,
        wgpu::Backend::Vulkan => 1,
        wgpu::Backend::Gl => 2,
        _ => 3,
    };
    AdapterRank { software, device_type, backend }
}

fn request_adapter_raw(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'_>>,
) -> Option<wgpu::Adapter> {
    pollster::block_on(request_adapter(instance, compatible_surface))
}

/// Replaces the adapter-request half of `WgpuDrv`'s future `Init`
/// (plan's "Device creation" bullet). Returns the adapter's name and
/// backend on success, or `None` on total failure (the real C++
/// forwarding function will turn that into the plan's `appErrorf(
/// TEXT("WgpuDrv: no compatible GPU adapter (tried %s)"), ...)` once it
/// exists). Headless (no surface) -- `create_device_sync` is the one
/// that supports an optional surface.
pub fn request_adapter_sync(choice: BackendChoice) -> Option<(String, wgpu::Backend)> {
    let adapter = request_adapter_raw(&build_instance(choice), None)?;
    let info = adapter.get_info();
    Some((info.name, info.backend))
}

/// Result of `create_device_sync`. A plain struct instead of a growing
/// tuple: positional fields were getting hard to read correctly at
/// call sites. Holds the `Instance`/`Adapter` (and `Surface`, if one
/// was requested) alongside the `Device`/`Queue` so the whole group
/// stays alive and drops together -- dropping the `Instance` early
/// while the `Device`/`Surface` are still in use would be a use-
/// after-free at the API boundary wgpu cannot catch for us. Field
/// order is drop order (Rust drops struct fields in declaration
/// order): `surface` first, `instance` last, so the root owner of
/// everything outlives every resource built from it.
pub struct CreatedDevice {
    /// `Some` only if `create_device_sync` was given a
    /// `create_surface` closure that succeeded. Caller-owned window
    /// resources behind the surface (e.g. the `SDL_MetalView` on
    /// macOS) must outlive this field -- drop `CreatedDevice` (or at
    /// least take and drop `surface` specifically) before destroying
    /// them.
    pub surface: Option<wgpu::Surface<'static>>,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// Kept (not dropped once `request_device` returns -- it takes
    /// `&self`, not `self`) so callers can query real
    /// surface/adapter compatibility themselves, e.g.
    /// `surface.get_capabilities(&adapter)`, rather than only trusting
    /// that `surface.is_some()` means something (it doesn't by
    /// itself: a failed `create_surface` closure already makes
    /// `create_device_sync` return `None` before this struct exists
    /// at all, so `surface.is_some()` alone is tautological once you
    /// have a `CreatedDevice` -- caught on review, see this crate's
    /// own tests for the real check).
    pub adapter: wgpu::Adapter,
    pub adapter_name: String,
    pub backend: wgpu::Backend,
    /// The adapter's own limits, which `required_limits` was set to --
    /// `device.limits()` is guaranteed equal to this (not re-queried
    /// here; returned so callers, including this module's own tests,
    /// can check that guarantee against the real API instead of taking
    /// it on faith).
    pub adapter_limits: wgpu::Limits,
    pub instance: wgpu::Instance,
}

/// Replaces the device/queue-request half of `WgpuDrv`'s future `Init`
/// (plan's "Device creation" bullet). `create_surface`, if given, is
/// called with the freshly-built `Instance` *before* the adapter is
/// requested, and the resulting `Surface` (if `Ok`) is passed as
/// `compatible_surface` to `request_adapter` -- wgpu's own
/// compatibility check is instance-scoped, so sharing one `Instance`
/// between surface and adapter creation (not two separate ones, an
/// earlier version of this function's own mistake, caught on review)
/// is what makes that check mean anything. `None` skips surface
/// creation entirely (headless, today's only real caller via
/// `hp2_rs_wgpu_create` until window-surface wiring into
/// `UWgpuRenderDevice::Init` lands).
///
/// `required_limits: adapter.limits()`, not `Limits::default()`:
/// `request_device` *panics* (not `Err`, confirmed in `wgpu-30.0.1/
/// src/api/adapter.rs`'s own doc comment) if the requested limits
/// exceed what the adapter actually supports, and `Limits::default()`
/// is a fixed WebGPU-spec baseline that a GL/GLES backend -- the
/// plan's own Raspberry Pi fallback -- can fall short of. Asking for
/// exactly `adapter.limits()` can never exceed what the adapter
/// reports, by construction, so this can never hit that panic.
/// Placeholder, not the final policy: `adapter.limits()` means
/// renderer code validated only on a high-end adapter (this machine's
/// M5 reports `max_texture_dimension_2d=32768`) can end up silently
/// depending on capability a lower-end backend doesn't have -- nothing
/// here catches that until it's actually run on one. Once the
/// renderer's real per-feature requirements are known, replace this
/// with a fixed, deliberately-chosen baseline (e.g.
/// `Limits::downlevel_webgl2_defaults()` raised to exactly the texture/
/// buffer sizes HP2 needs, via `.using_resolution(adapter.limits())`)
/// and fail with a clear error when an adapter can't meet it, rather
/// than silently taking whatever the adapter happens to offer. Returns
/// `None` on total failure (same real-C++-forwarding note as
/// `request_adapter_sync`).
/// Matches the plan's "on `None`, retry with `force_fallback_adapter:
/// false` and `Backends::GL` only" exactly: if `choice`'s own backend
/// set finds no adapter at all, and `choice` was not itself already
/// GL-only, this tries once more with a fresh `Instance` built from
/// `Backends::GL` alone before giving up for real. `force_fallback_
/// adapter` is already `false` by default on `RequestAdapterOptions`
/// (confirmed in `wgpu-types-30.0.1/src/adapter.rs`'s own struct
/// definition -- a plain `bool` field, `..Default::default()` already
/// used by `request_adapter_raw`), so nothing extra is needed there.
/// `create_surface` takes `Fn`, not `FnOnce`: the retry needs to call
/// it a second time against the second, GL-only `Instance` -- every
/// real caller's closure (e.g. `hp2_rs_wgpu_create`'s, capturing a
/// `Copy` raw `ns_view` pointer and forwarding it to `macos::
/// create_surface_from_ns_view`) is trivially re-callable, so this is
/// not a real constraint on callers, just a tighter bound than the
/// single-attempt version needed.
pub fn create_device_sync(
    choice: BackendChoice,
    create_surface: Option<
        impl Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError>,
    >,
) -> Option<CreatedDevice> {
    pollster::block_on(create_device(choice, create_surface))
}

/// Creates a device through the normal renderer policy without blocking the host event loop.
/// The surface factory is called again if the GL fallback is attempted.
pub async fn create_device(
    choice: BackendChoice,
    create_surface: Option<
        impl Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError>,
    >,
) -> Option<CreatedDevice> {
    if let Some(created) = create_device_once(choice, create_surface.as_ref()).await {
        return Some(created);
    }
    if choice == BackendChoice::Gl {
        return None;
    }
    create_device_once(BackendChoice::Gl, create_surface.as_ref()).await
}

/// Android: names the adapter and what it lacks against wgpu's desktop baseline (the
/// features the renderer asks for, `Limits::default()` and the downlevel flags), so a
/// device or emulator report says which GPU fallbacks the renderer needs there.
#[cfg(target_os = "android")]
fn report_android_adapter(adapter: &wgpu::Adapter, surface: Option<&wgpu::Surface<'_>>) {
    let info = adapter.get_info();
    eprintln!(
        "WgpuDrv: adapter \"{}\" backend={} type={:?} driver=\"{} {}\"",
        info.name,
        backend_name(info.backend),
        info.device_type,
        info.driver,
        info.driver_info
    );
    if let Some(surface) = surface {
        let capabilities = surface.get_capabilities(adapter);
        eprintln!(
            "WgpuDrv: surface formats={:?} present_modes={:?} alpha={:?}",
            capabilities.formats, capabilities.present_modes, capabilities.alpha_modes
        );
    }
    let missing_features = wgpu::Features::TEXTURE_COMPRESSION_BC.difference(adapter.features());
    if !missing_features.is_empty() {
        eprintln!("WgpuDrv: adapter lacks features {missing_features:?}");
    }
    let downlevel = adapter.get_downlevel_capabilities();
    let missing_flags = wgpu::DownlevelFlags::all().difference(downlevel.flags);
    if !missing_flags.is_empty() {
        eprintln!(
            "WgpuDrv: adapter lacks downlevel flags {missing_flags:?} (shader model {:?})",
            downlevel.shader_model
        );
    }
    let mut below = Vec::new();
    wgpu::Limits::default().check_limits_with_fail_fn(&adapter.limits(), false, |name, default, actual| {
        below.push(format!("{name}={actual} (default {default})"));
    });
    if !below.is_empty() {
        eprintln!("WgpuDrv: adapter limits outside the desktop default: {}", below.join(", "));
    }
}

/// Creates a surface that retains its native window until the surface is dropped.
pub fn create_window_surface(
    instance: &wgpu::Instance,
    window: impl wgpu::DisplayAndWindowHandle + 'static,
) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError> {
    instance.create_surface(window)
}

/// Creates a surface on the canvas installed by the Emscripten host.
///
/// # Safety
/// The host's `Module.canvas` must stay live and fixed until the surface drops.
#[cfg(target_os = "emscripten")]
pub unsafe fn create_emscripten_surface(
    instance: &wgpu::Instance,
) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError> {
    use raw_window_handle::{RawDisplayHandle, RawWindowHandle, WebDisplayHandle, WebWindowHandle};
    // SAFETY: Emscripten EGL uses Module.canvas as its default window.
    unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Web(WebDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::Web(WebWindowHandle::new(0)),
        })
    }
}

#[cfg(all(test, target_os = "macos"))] // Only the real Metal surface test drives it.
fn try_create_device_once(
    choice: BackendChoice,
    create_surface: Option<
        &impl Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError>,
    >,
) -> Option<CreatedDevice> {
    pollster::block_on(create_device_once(choice, create_surface))
}

async fn create_device_once(
    choice: BackendChoice,
    create_surface: Option<
        &impl Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError>,
    >,
) -> Option<CreatedDevice> {
    #[cfg(target_family = "wasm")]
    if !wgpu::Instance::enabled_backend_features().intersects(choice.to_wgpu()) {
        eprintln!(
            "WgpuDrv: requested {choice:?}; compiled backends: {:?}",
            wgpu::Instance::enabled_backend_features()
        );
        return None;
    }
    let instance = build_instance(choice);
    let surface = match create_surface {
        Some(f) => match f(&instance) {
            Ok(surface) => Some(surface),
            Err(error) => {
                #[cfg(target_family = "wasm")]
                eprintln!("WgpuDrv: browser surface creation failed: {error:?}");
                #[cfg(target_os = "android")]
                eprintln!("WgpuDrv: {choice:?} surface creation failed: {error}");
                #[cfg(not(any(target_family = "wasm", target_os = "android")))]
                let _ = error;
                return None;
            }
        },
        None => None,
    };
    let adapter = request_adapter(&instance, surface.as_ref()).await;
    // Phones report each failed step: there is no desktop fallback to explain it.
    #[cfg(target_os = "android")]
    if adapter.is_none() {
        eprintln!("WgpuDrv: no {choice:?} adapter compatible with the surface");
    }
    let adapter = adapter?;
    #[cfg(target_os = "android")]
    report_android_adapter(&adapter, surface.as_ref());
    // A non-null surface that is actually incompatible with the
    // adapter (empty format list -- wgpu-types-30.0.1/src/surface.rs's
    // own doc comment on `SurfaceCapabilities::formats`: "Returns an
    // empty vector if the surface is incompatible with the adapter")
    // is as much a real failure as no adapter at all: a surface that
    // can never be configured is useless to the caller. Checked here,
    // not left for callers to discover later -- an earlier version of
    // this crate only checked `surface.is_some()` in one caller's own
    // test, which was vacuous (caught on review): this validates the
    // actual production path every caller goes through, not just a
    // test-only assertion.
    if let Some(surface) = &surface
        && surface.get_capabilities(&adapter).formats.is_empty()
    {
        return None;
    }
    let info = adapter.get_info();
    let adapter_limits = adapter.limits();
    // Real `SupportsS3TC`'s own graceful degradation (SetTexture.cpp:
    // 233: `if (!SupportsS3TC && IsHP2CompressedTexture(Info.Format))
    // UnsupportedTexture = true;`, not a hard failure) -- requesting
    // an unsupported feature would make request_device itself fail
    // outright, so this intersects with what the real adapter actually
    // reports rather than requiring it unconditionally. Checked again
    // at actual DXT1 upload time via `device.features()` (what was
    // actually granted, not just requested) -- `texture::texture_bytes`'s
    // own doc already has the real per-format byte-size formula this
    // compressed-format path depends on.
    let mut required_features = adapter.features().intersection(wgpu::Features::TEXTURE_COMPRESSION_BC);
    if std::env::var_os("HP2_GPU_TIMING").is_some() {
        if adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            required_features |= wgpu::Features::TIMESTAMP_QUERY;
        } else {
            eprintln!("<HP2_GPU> unavailable=timestamp-query-unsupported adapter={}", info.name);
        }
    }
    let device = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("hp2-wgpu device"),
            required_limits: adapter_limits.clone(),
            required_features,
            ..Default::default()
        })
        .await;
    #[cfg(target_os = "android")]
    if let Err(error) = &device {
        eprintln!("WgpuDrv: {} request_device failed: {error}", info.name);
    }
    let (device, queue) = device.ok()?;
    Some(CreatedDevice {
        surface,
        device,
        queue,
        adapter,
        adapter_name: info.name,
        backend: info.backend,
        adapter_limits,
        instance,
    })
}

/// Specific result of `lock_frame`, not a bare bool: a bool would
/// hide exactly which step failed and which real
/// `wgpu::CurrentSurfaceTexture` variant was observed -- needed both
/// to diagnose failures (a bare bool hid the real cause of this
/// enum's own predecessor's first failing run, caught on review
/// before a comment that guessed at the cause, wrongly claiming it
/// was "confirmed empirically", ever landed) and so this crate's own
/// callers never have to guess either.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameOutcome {
    /// Configured, acquired, and presented a frame.
    Presented = 0,
    /// `created.surface` was `None` (headless device).
    NoSurface = 1,
    /// `Surface::get_default_config` returned `None`: the surface has
    /// zero supported formats or present modes for this adapter.
    NoDefaultConfig = 2,
    /// `get_current_texture` returned `Timeout`.
    Timeout = 3,
    /// `get_current_texture` returned `Occluded` (window minimized or
    /// behind another window -- or, on macOS, possibly never actually
    /// mapped to the screen). Nothing is presented, but the real scene
    /// is rendered offscreen for engine readback, including screenshot
    /// commands issued without PNG capture or fidelity reporting.
    Occluded = 4,
    /// `get_current_texture` returned `Outdated`.
    Outdated = 5,
    /// `get_current_texture` returned `Lost`.
    Lost = 6,
    /// `get_current_texture` returned `Validation`.
    Validation = 7,
    /// Not returned by `lock_frame` itself -- reserved for its FFI
    /// wrapper (`hp2-ffi`'s `hp2_rs_wgpu_lock`) to report a null
    /// `handle`, without reusing any of the above codes to mean
    /// something they do not.
    InternalError = 8,
    /// Not returned by `lock_frame` itself -- reserved for its FFI
    /// wrapper to pass as `guard`'s `on_panic` value, distinct from
    /// `InternalError`, so a caught panic (`hp2-ffi-support::guard`
    /// logs it via `log::error!`, which a standalone ctest binary may
    /// have no logger installed to show) is still distinguishable
    /// from a plain null-handle call in the returned code itself, not
    /// only in a log that might not be visible.
    Panicked = 9,
    /// A real offscreen frame was started without acquiring a surface.
    CaptureOnly = 10,
}
/// Failure to configure a real surface for a requested viewport size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceConfigureError {
    NoSurface,
    NoDefaultConfig,
}

/// What `lock_frame`/`begin_offscreen_frame` actually acquired:
/// either a real `wgpu::SurfaceTexture` or an offscreen target with
/// nothing to present.
/// Split out specifically so this crate's own tests can exercise the
/// real `lock_frame`/`unlock_frame` encoder-and-draw-queue machinery
/// end to end against an offscreen texture, not a hand-rolled replica
/// of it (caught on review: wgpu surfaces are always backed by a real
/// OS window -- there is no "offscreen surface" -- so without this
/// split, the real bug class this whole refactor exists to catch
/// could only ever be tested by manually reproducing lock_frame's own
/// logic by hand, which cannot prove the *actual* `RenderLoop` code
/// is correct, only that a hand-written copy of its reasoning is).
enum FramePresentable {
    Surface(wgpu::SurfaceTexture),
    Offscreen,
    /// `lock_frame` got `Occluded`. Keep a real completed scene available
    /// for engine readback without presenting it. Capture configuration
    /// must not determine whether normal screenshot commands can work.
    CaptureOnly(wgpu::Texture),
}

/// One in-flight frame between `lock_frame`/`begin_offscreen_frame`
/// and `unlock_frame`: what was acquired (`FramePresentable`), the
/// `TextureView` built from it (`encoder.begin_render_pass` needs a
/// `&TextureView`, not the texture itself), and the `CommandEncoder`
/// the clear render pass -- and now, any queued draws -- are recorded
/// into. `presentable`/`view` are both read in `unlock_frame` (`view`
/// only transitively, via the encoder already holding everything it
/// needs -- kept here anyway so this struct, not a borrow of it, is
/// what crosses the `lock_frame`/`unlock_frame` boundary;
/// Unpresented surface frames require reconfiguration: dropping their
/// textures alone does not return Vulkan swapchain images.
struct InProgressFrame {
    size: (u32, u32),
    /// At least one color-writing batch has been dispatched this frame.
    /// A scaled world cannot safely replace such a background: downsampling
    /// it would destroy full-resolution PreRender UI.
    color_drawn: bool,
    presentable: FramePresentable,
    /// Where this frame's draws go: `RenderLoop::scene_target` for
    /// surface and capture-only frames, or the caller's own texture for
    /// `begin_offscreen_frame`.
    view: wgpu::TextureView,
    /// Post-process destination (`unlock_frame` with `present`): the
    /// acquired surface texture or the capture-only target. `None` for
    /// `begin_offscreen_frame`, which draws straight into its target.
    output: Option<wgpu::TextureView>,
    encoder: wgpu::CommandEncoder,
    gpu_sample: Option<gpu_timing::Sample>,
    /// The real color target format, needed to lazily build/reuse a
    /// `draw::SimpleLinePipeline` matching it when flushing queued
    /// line draws in `unlock_frame` -- read directly from the real
    /// acquired texture (`lock_frame`) or the caller-given offscreen
    /// one (`begin_offscreen_frame`), not assumed or re-derived from
    /// surface config each time.
    color_format: wgpu::TextureFormat,
    color_sampleable: bool,
    samples: u32,
    /// `true` if `get_current_texture` returned `Suboptimal`, not
    /// `Success` -- `unlock_frame` clears `configured_size` for this
    /// case the same way `lock_frame` already does for `Outdated`,
    /// since `Suboptimal`'s own meaning is "usable now, but
    /// reconfigure soon" (`Surface::get_current_texture`'s own doc).
    /// Deferred to `unlock_frame`, not done here: the frame is still
    /// in flight at this point, and reconfiguring before it is
    /// submitted/presented would be premature. Always `false` for
    /// `FramePresentable::Offscreen` -- no surface, nothing to
    /// reconfigure.
    suboptimal: bool,
}

/// Per-live-`CreatedDevice` tally of every `lock_frame` outcome, not
/// just the latest one: a single real/production run can mix
/// `Presented` and `Occluded` calls across many ticks (confirmed on
/// this project's own real `hp2_game -window -testticks=60` run,
/// which got `Occluded` on all 60 of 60 ticks -- see `WgpuDrv.h`'s
/// own doc), so a single last-outcome value would hide that a run
/// consisting entirely of failures still "completed" without ever
/// actually drawing anything. `UWgpuRenderDevice::Exit` logs these
/// counts; `Build/run_wgpu_smoke.py` uses that log line to tell a run
/// that really presented frames apart from one that merely didn't
/// crash while trying to.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameCounts {
    pub presented: u32,
    pub occluded: u32,
    pub outdated: u32,
    pub other_failure: u32,
}

/// One real queued `Draw2DLine` call (`RenderLoop::queue_line`'s own
/// doc has the full contract): `p1`/`p2` already screen-to-clip-
/// transformed (`draw_2d_line_screen_to_coords`'s own real output,
/// not raw screen pixels), `color` the real `DrawColor`. Carries no
/// segment index of its own -- that now lives on the owning `Batch`
/// (every line in one `BatchPayload::Lines` group shares one real
/// `SetSceneNode` call's segment, by construction of `queue_line`
/// itself), not duplicated per entry the way an earlier version of
/// this struct did.
struct QueuedLine {
    p1: [f32; 3],
    p2: [f32; 3],
    color: [f32; 4],
}

/// One real queued `DrawTile` call's own real quad geometry
/// (`tile_quad_corners`'s own real output, already screen-to-clip-
/// transformed the same way `QueuedLine::p1`/`p2` are -- both apply
/// the identical real `RFX2 * Z * (coord - FX2)` formula, just to a
/// quad's four corners instead of a line's two endpoints) plus the
/// real per-draw `DrawColor`/`DrawFlags` (`compute_tile_draw_color`/
/// `compute_tile_draw_flags`'s own real output). Carries no segment
/// or texture `cache_id` of its own -- both live on the owning
/// `Batch`/`BatchPayload::Tiles`, same reasoning as `QueuedLine`.
struct QueuedTile {
    corners: draw::TileQuadCorners,
    draw_color: [f32; 4],
    draw_flags: u32,
}

/// One real queued `Draw2DPoint` call's own real quad geometry
/// (`point_quad_corners`'s own real output) plus the real per-draw
/// `DrawColor` (`Color.W` already forced to `1.0` -- `queue_point`'s
/// own doc has the full real reasoning, same as `QueuedLine::color`).
/// Carries no segment of its own, same reasoning as `QueuedLine`/
/// `QueuedTile`.
struct QueuedPoint {
    corners: draw::PointQuadCorners,
    color: [f32; 4],
}

/// One real queued `DrawTriangles` call's own real mesh: its own
/// already-index/fan-resolved flat triangle-list vertices (`draw::
/// GouraudVertexInput`, the real `BufferVert`-extracted per-vertex
/// data, C++'s own responsibility to resolve from the real `Pts`/
/// `Indices` arrays before calling in -- `RenderLoop::queue_triangles`'
/// own doc has the full real reasoning for why that resolution lives
/// on the caller side, not here) plus the real per-draw `DiffuseInfo`/
/// `DrawColor`/`DrawFlags` (`PrepareGouraudCall`'s own scoped-down
/// output this crate's own `queue_triangles` computes). Carries no
/// segment or texture `cache_id` of its own, same reasoning as
/// `QueuedTile`.
struct QueuedTriangleMesh {
    vertices: Vec<draw::GouraudVertexInput>,
    diffuse_info: [f32; 4],
    draw_color: [f32; 4],
    draw_flags: u32,
}

/// One real queued `DrawComplexSurface` call's own real surface: its
/// own flat fan-triangulated vertex coords (real `FSavedPoly`
/// linked-list polygons, already triangulated -- `RenderLoop::queue_
/// complex_surface`'s own doc has the full real reasoning for why
/// this crate's own CPU-buffer-then-upload-once architecture needs
/// no equivalent of the real source's own mid-call vertex-buffer-
/// capacity flush-restart, DrawComplex.cpp:213-229) plus the real
/// per-draw `DiffuseUV`/`LightMapUV`/`FogMapUV`/`DiffuseInfo`/`XAxis`/
/// `YAxis`/`DrawFlags` (`DrawComplexSurface`/`SetTextureHelper`'s own
/// scoped-down real output this crate's own `queue_complex_surface`
/// computes). Carries no segment or texture `cache_id`s of its own,
/// same reasoning as `QueuedTile`.
struct QueuedComplexSurface {
    vertices: Vec<draw::ComplexVertexInput>,
    diffuse_uv: [f32; 4],
    light_map_uv: [f32; 4],
    fog_map_uv: [f32; 4],
    diffuse_info: [f32; 4],
    x_axis: [f32; 4],
    y_axis: [f32; 4],
    draw_flags: u32,
}

/// One ordered entry in `RenderLoop::batches`. Either queued lines or
/// queued tiles for one real segment (`Batch::segment`, an index into
/// `RenderLoop::frame_uniforms_segments` -- same real meaning as
/// `QueuedLine`'s own former `segment` field) -- and, for tiles only,
/// one bound texture (`cache_id`).
///
/// Matches the real source's own flush-on-state-change behavior,
/// confirmed by direct re-read of three separate real call sites, not
/// assumed from any one of them alone: `Draw2DLine`/`Draw2DPoint`/
/// `DrawTile` each call `SetProgram` with their own distinct shader
/// program at their own entry point (`DrawSimple.cpp:60,100,162,214`,
/// `DrawTile.cpp:31`), and `SetProgram` flushes whatever the
/// previously active program had buffered before switching
/// (`XOpenGL.cpp:2978-2995`, `ShaderProgramImpl::DeactivateShader`'s
/// own `Flush(false)` call, `XOpenGL.h:1574-1577`) -- a primitive-
/// kind change is a real flush boundary. Separately, binding a
/// *different* texture than whatever a shader's own TMU already has
/// bound is *also* a real flush boundary, for tiles specifically:
/// `SetTexture.cpp:502` bails out early (no flush) only when the
/// requested texture is already bound and not stale; otherwise
/// `SetTexture.cpp:515` flushes `Shaders[ActiveProgram]` before
/// rebinding -- confirmed by direct re-read, not inferred from
/// `SubmitTileBatch`'s own flush conditions alone (`DrawTile.cpp:
/// 188-197`), which do *not* check the bound texture at all (the
/// real per-draw `DrawCallParams` entry carries its own bindless
/// texture handle, so multiple distinct textures actually can
/// coexist within one already-*flushed*-and-newly-started real GL
/// batch -- but only until the *next* `SetTexture` call changes the
/// binding again, which is exactly the real flush this models). This
/// Rust port's own `TilePipeline::record` binds one `texture_view`/
/// `sampler` pair per call (no bindless equivalent), so here a
/// texture change is unconditionally a new batch, matching the real
/// `SetTexture.cpp:502/515` behavior exactly rather than diverging
/// from it for portability reasons (an earlier version of this doc
/// wrongly attributed the need to this port's own lack of bindless
/// textures alone -- corrected on review after re-reading `SetTexture.
/// cpp:499-515` directly: the real engine flushes on texture change
/// too, just from a different call site than `SubmitTileBatch`'s own
/// buffer-full/blend-state checks).
///
/// An earlier version of this crate's own design (before `queue_tile`
/// existed) used a single flat `queued_lines: Vec<QueuedLine>`, with
/// no equivalent for tiles even contemplated yet -- a hypothetical
/// separate `queued_tiles: Vec<QueuedTile>`, flushed in its own fixed-
/// order loop after all lines, would have been wrong for any real
/// frame that interleaves `Draw2DLine` and `DrawTile` calls within one
/// segment (editor grid-plus-icon overlays are a real, reachable
/// example): final compositing (both pipelines use `blend: None`, so
/// whichever draw lands on a given pixel *last* wins outright) must
/// follow real call order, not a per-primitive-kind fixed order.
/// `batches` is one single ordered `Vec`; `queue_line`/`queue_tile`/
/// `queue_point`/`queue_triangles`/`queue_complex_surface` each
/// either extend the last batch (same segment, same kind, same
/// `cache_id`(s) for tiles/triangles/complex surfaces) or push a
/// brand new one -- `unlock_frame` then replays `batches` in push
/// order, which is real call order.
enum BatchPayload {
    Lines(Vec<QueuedLine>),
    Tiles {
        cache_id: u64,
        entries: Vec<QueuedTile>,
    },
    Points(Vec<QueuedPoint>),
    Triangles {
        cache_id: u64,
        meshes: Vec<QueuedTriangleMesh>,
    },
    Complex {
        diffuse_cache_id: u64,
        /// `None` when the real `Surface.LightMap`/`FogMap` was null
        /// for every surface in this batch (the real dummy-texture
        /// case, `RenderLoop::dummy_texture`'s own doc has the full
        /// real reasoning) -- a batch boundary on this field changing
        /// matches the real per-layer `SetTexture` TMU-staleness
        /// check the same way `Tiles`'/`Triangles`' own `cache_id`
        /// already does, not a simplification specific to this
        /// variant.
        light_map_cache_id: Option<u64>,
        fog_map_cache_id: Option<u64>,
        surfaces: Vec<QueuedComplexSurface>,
    },
}

impl BatchPayload {
    // Bits distinguish tile/triangle, diffuse, light and fog readers.
    fn texture_reads(&self) -> [(Option<u64>, u8); 3] {
        match self {
            Self::Tiles { cache_id, .. } | Self::Triangles { cache_id, .. } => {
                [(Some(*cache_id), 1), (None, 0), (None, 0)]
            }
            Self::Complex { diffuse_cache_id, light_map_cache_id, fog_map_cache_id, .. } => {
                [(Some(*diffuse_cache_id), 2), (*light_map_cache_id, 4), (*fog_map_cache_id, 8)]
            }
            Self::Lines(_) | Self::Points(_) => [(None, 0); 3],
        }
    }
}

struct TextureTrace {
    frame: u64,
    start_frame: u64,
    input_frame: Option<u64>,
    updates: u64,
    emitted: u32,
}

struct Batch {
    segment: usize,
    /// Blend/color-mask/depth state every draw in this batch shares
    /// (`draw::RenderState`). A change starts a new batch, matching
    /// XOpenGL's flush on `WillBlendStateChange` (SetTexture.cpp:690-695)
    /// and on a `LineFlags` change (DrawSimple.cpp:34-45).
    state: draw::RenderState,
    payload: BatchPayload,
}

/// `RenderLoop`'s per-kind pipeline caches (`RenderLoop::line_pipelines`).
type PipelineCache<P> = std::collections::HashMap<(wgpu::TextureFormat, draw::RenderState, u32), P>;

/// Per-`CreatedDevice` state that must persist across the
/// `lock_frame`/`unlock_frame` pair (`UWgpuRenderDevice::Lock`/
/// `Unlock`'s future Rust half) and across repeated Lock/Unlock
/// cycles: `configured_size` so every `lock_frame` call does not
/// reconfigure the surface (`Surface::configure`'s own doc: "If the
/// surface is already configured, this will wait for the GPU to come
/// idle before recreating the swapchain" -- real per-frame cost, not
/// just wasted work, if done when the size has not actually changed).
/// One `RenderLoop` per live `CreatedDevice`; `WgpuHandle` (`hp2-ffi`)
/// owns both together.
pub struct RenderLoop {
    configured_size: Option<(u32, u32)>,
    /// Tracks the real `PresentMode` `lock_frame` last configured the
    /// surface with -- alongside `configured_size`, so a `UseVSync`
    /// ini-key change (without a matching resolution change) still
    /// triggers a real `surface.configure` on the next `lock_frame`
    /// call instead of being silently ignored until the next resize.
    configured_present_mode: Option<wgpu::PresentMode>,
    in_progress: Option<InProgressFrame>,
    // Readers encoded in the current frame; allocation is retained across frames.
    encoded_texture_reads: std::collections::HashMap<u64, u8>,
    gpu_timing: Option<gpu_timing::GpuTiming>,
    texture_trace: Option<TextureTrace>,
    counts: FrameCounts,
    /// One real GPU buffer per `set_scene_node` call since the last
    /// `lock_frame`/`begin_offscreen_frame` -- the real per-segment
    /// fix for a real bug an earlier version of this crate's own
    /// design had (caught on review before any draw call ever shipped
    /// against it): `SetSceneNode` runs many times per real frame
    /// (confirmed: exactly 3 per tick in a real wgpu-smoke.log run --
    /// the 3D world, editor orthographic viewports, HUD/Canvas, plus
    /// any mirrors/portals/sub-viewports), and `queue.write_buffer`
    /// does not apply at the call site -- it stages the write,
    /// applied at the next `queue.submit`, before any command in that
    /// submit runs. A single shared buffer overwritten in place on
    /// every call would mean every draw in one submit saw only the
    /// *last* `SetSceneNode` call's matrices, not its own segment's.
    /// Each segment is `528` bytes (`FrameUniforms`' own real size --
    /// checked by a test below rather than assumed to stay in sync if
    /// the struct's own field list ever changes); a small, separate
    /// `wgpu::Buffer` per segment, not one larger buffer with dynamic-
    /// offset slots -- real per-frame segment counts are small
    /// (single digits, per the same real log evidence above), so N
    /// tiny allocations is simpler and no less correct than dynamic
    /// offsets, and avoids rewriting `SimpleLinePipeline`/
    /// `TilePipeline`'s own already-verified `layout: None`-derived
    /// bind group layouts (switching to dynamic offsets needs an
    /// explicit, hand-written layout for every group in every
    /// pipeline, not just group 0 -- a real, separate, higher-risk
    /// change this fix does not need). Cleared at the start of every
    /// real `lock_frame`/`begin_offscreen_frame` call (regardless of
    /// that call's own outcome -- a stale segment from a previous,
    /// already-flushed frame must never leak into the next one).
    frame_uniforms_segments: Vec<wgpu::Buffer>,
    /// Appended by `queue_line`/`queue_tile`, drained and recorded
    /// into the real in-progress frame's own `CommandEncoder` by
    /// `unlock_frame`, *after* the clear pass that encoder already
    /// holds -- not drawn immediately per call (this crate's own todo
    /// list already tracked that as a real, serious bug: `lock_frame`
    /// only records its clear pass without submitting it, so an
    /// immediate per-call submit would run before the still-
    /// unsubmitted clear and get wiped out by it; see `draw::
    /// LineDrawCall`'s own doc for the full reasoning). One single
    /// ordered `Vec<Batch>`, not a separate queue per primitive kind
    /// -- `Batch`'s own doc has the full reasoning (real call-order
    /// compositing) and the real flush-boundary citations (primitive-
    /// kind change, segment change, texture change for tiles).
    /// `unlock_frame` replays `batches` in push order, chunking each
    /// batch's own contents into `draw::MAX_DRAWS`-sized `record()`
    /// calls, re-indexing local `draw_id`s fresh per chunk -- not one
    /// call for the whole frame sharing a single (wrong, per the
    /// `frame_uniforms_segments` field above) `FrameUniforms` buffer.
    batches: Vec<Batch>,
    /// One pipeline per `(color format, draw::RenderState)` actually
    /// used, built lazily in `dispatch_batches` (wgpu bakes blend,
    /// color mask and depth state into the pipeline, where XOpenGL
    /// sets them as global GL state in `SetBlend`/`SetDepth`).
    line_pipelines: PipelineCache<draw::SimpleLinePipeline>,
    tile_pipelines: PipelineCache<draw::TilePipeline>,
    point_pipelines: PipelineCache<draw::SimpleTrianglePipeline>,
    gouraud_pipelines: PipelineCache<draw::GouraudPipeline>,
    complex_pipelines: PipelineCache<draw::ComplexPipeline>,
    /// `draw::DEPTH_FORMAT` depth buffer matching the in-progress
    /// frame's color target size, (re)created by the frame-begin
    /// functions and cleared to 1.0 there (XOpenGL.cpp:2528-2550) and
    /// by `clear_z`.
    depth_target: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// Real `BindMap`'s own role (`texture.rs`'s own `TextureCache`
    /// doc has the full real citation) -- persists across frames
    /// (unlike `batches`/`frame_uniforms_segments`, never cleared by
    /// `lock_frame`/`begin_offscreen_frame`/`unlock_frame`), matching
    /// the real `BindMap`'s own lifetime: uploaded textures stay
    /// resident until the real engine itself invalidates/replaces
    /// them, not just for one frame.
    texture_cache: texture::TextureCache,
    /// One `wgpu::Sampler` per distinct `texture::SamplerKey` in use,
    /// created lazily in `dispatch_batches` for every resident texture
    /// a batch references. Replaces an earlier single
    /// `SamplerDescriptor::default()` sampler (ClampToEdge + Nearest)
    /// whose clamping collapsed every tiling BSP texture (UVs outside
    /// 0..1) to its edge texels.
    samplers: std::collections::HashMap<texture::SamplerKey, wgpu::Sampler>,
    /// `texture::anisotropy_clamp(MaxAnisotropy)`, applied to every
    /// smooth sampler (`set_max_anisotropy`).
    anisotropy_clamp: u16,
    /// Real `UseSRGBTextures`: selects an sRGB-encoding swapchain
    /// format (`surface_color_format`). Off by default, like XOpenGL.
    srgb_framebuffer: bool,
    /// Extended-dynamic-range output (`[WgpuDrv.WgpuRenderDevice] HDR`).
    hdr: bool,
    /// Lazily created once this `RenderLoop`'s whole lifetime (unlike
    /// `texture_cache`'s own real per-`CacheID` entries, never
    /// invalidated/replaced): a real 1x1 opaque white GPU texture,
    /// bound as the real light-map/fog-map texture slot whenever a
    /// real `DrawComplexSurface` call's own `Surface.LightMap`/
    /// `FogMap` is null -- `complex.wgsl`'s own module doc has the
    /// full real reasoning for why WGSL needs *some* valid texture
    /// bound there regardless (it cannot conditionally declare a
    /// binding the way the real GLSL's own `#if OPT_HasLightMap`/
    /// `#if OPT_HasFogMap` can), and why its own color is never
    /// actually read in that case (`select()` discards the sampled
    /// value entirely whenever the corresponding `DrawFlags` bit is
    /// clear) -- deliberately *not* stored inside `texture_cache`
    /// itself (no risk of ever colliding with a real `CacheID`, and
    /// keeps "this is a real uploaded texture" and "this is an inert
    /// always-bound placeholder" two clearly separate kinds of state).
    dummy_texture: Option<texture::CachedTexture>,
    /// `HP2_CAPTURE_FRAMES` end-of-frame capture (`capture::FrameCapture`),
    /// read once from the environment on the first `lock_frame`, exactly
    /// like XOpenGL.cpp's own lazily-initialized `GFrameCapture`
    /// (`HPInitFrameCapture`, XOpenGL.cpp:2686-2705). `None` when capture
    /// is off -- one `getenv` per process, nothing else.
    capture: Option<capture::FrameCapture>,
    capture_initialized: bool,
    /// HiDPI backing scale (drawable pixels per logical window pixel),
    /// set by the C++ side before each `lock_frame` (`set_backing_scale`)
    /// and recorded per captured frame as `backing_scale_factor`, the
    /// same value XOpenGL.cpp:2728-2731 computes from SDL.
    backing_scale: f64,
    /// Fullscreen desktop uses a fixed drawable and a separate logical scene.
    logical_scene_size: Option<(u32, u32)>,
    present_viewport: Option<(f32, f32, f32, f32)>,
    /// Native-text glyph atlas (`text_atlas::TextAtlas`, XOpenGL's
    /// `FNativeTextAtlas`); its pages live in `texture_cache`
    /// (`native_text::NATIVE_TEXT_PAGE_CACHE_ID_BASE`).
    text_atlas: text_atlas::TextAtlas,
    /// Offscreen render target for `FramePresentable::CaptureOnly`
    /// frames, reused while its size and format still match.
    capture_target: Option<wgpu::Texture>,
    /// XOpenGL's `RenderColorTexture` (the FBO every frame renders
    /// into before `Unlock` blits it through `PostProcess_Prog`,
    /// XOpenGL.cpp:2771-2825): the draw target of surface and
    /// capture-only frames, recreated on size/format change.
    scene_target: Option<(wgpu::Texture, wgpu::TextureView)>,
    postprocess_pipeline: Option<(wgpu::TextureFormat, draw::PostProcessPipeline)>,
    /// `FrameUniforms` the post-process pass reads (`gamma`, `y_scale`),
    /// rewritten every blit from the last `set_scene_node` scene --
    /// XOpenGL's persistent `FrameState` holds the last
    /// `SetSceneNode`'s `GetViewportGamma` the same way.
    postprocess_uniforms: Option<wgpu::Buffer>,
    world_scale_state: world_scale::WorldScaleState,
    /// Set by every `set_scene_node` call -- the real `RFX2`/`RFY2`/
    /// `Frame->FX2`/`FY2` screen-to-clip transform `Draw2DLine`'s own
    /// real source applies (`DrawSimple.cpp:80,82`) is derived
    /// entirely from the most recent `SceneFrame`'s `fx`/`fy`/
    /// `is_ortho`/`effective_fov_angle`/`viewport_fov_angle` -- not
    /// from any separate `FSceneNode` parameter `Draw2DLine` itself
    /// receives beyond what `SetSceneNode` already captured, matching
    /// `UXOpenGLRenderDevice`'s own real `RFX2`/`RFY2` member fields
    /// (computed once per `SetSceneNode`, reused by every `Draw2DLine`
    /// call that frame -- `queue_line`'s own doc has the full
    /// reasoning). `None` until the first `set_scene_node` call --
    /// `queue_line` drops the draw cleanly in that case (a real,
    /// reachable edge case, not a caller bug: `Draw2DLine` called
    /// before any `SetSceneNode` this session).
    last_scene: Option<SceneFrame>,
}

/// A validated logical target pair that does not replace the active frame targets.
pub struct PreparedLogicalTargets {
    color: (wgpu::Texture, wgpu::TextureView),
    depth: (wgpu::Texture, wgpu::TextureView),
}

impl Default for RenderLoop {
    fn default() -> Self {
        Self::new()
    }
}

/// Groups `RenderLoop::queue_tile`'s real inputs (clippy's
/// `too_many_arguments`, same reasoning as `draw::TileQuadRequest`
/// above -- this struct is one level higher: `DrawTile`'s own real
/// `FTextureInfo`-sourced fields (`cache_id`, `u_scale`, `v_scale`,
/// `texture_alpha`) plus its own direct real parameters, not yet
/// `rfx2`/`rfy2` which `queue_tile` itself derives from `self.
/// last_scene`). `cache_id` must already be `fix_cache_id`'s own
/// output (`texture.rs`'s own doc), matching `self.texture_cache`'s
/// own real lookup key. `u_scale`/`v_scale` are the real `FTextureInfo::
/// UScale`/`VScale` fields `texture_uv_mult` needs, read fresh from
/// whichever real `FTextureInfo` this specific `DrawTile` call
/// received -- not cached, same real per-bind-freshness reasoning as
/// `fx2`/`fy2` below. `texture_alpha` is `compute_tile_draw_color`'s
/// own real `Option<f32>` input (`None` for a real null `Info.
/// Texture`, confirmed real-reachable, `Some(Info.Texture->Alpha)`
/// otherwise). `fx2`/`fy2` are the real `Frame->FX2`/`FY2` the actual
/// `DrawTile` call site itself received, same real per-call-not-
/// cached reasoning `queue_line`'s own `fx2`/`fy2` parameters already
/// establish (`draw_2d_line_screen_to_coords`'s own doc has the full
/// citation) -- `DrawTile.cpp:219` etc. read `Frame->FX2`/`FY2` the
/// identical way `DrawSimple.cpp:80,82` does.
pub struct TileDrawRequest {
    pub cache_id: u64,
    pub x: f32,
    pub y: f32,
    pub xl: f32,
    pub yl: f32,
    pub u: f32,
    pub v: f32,
    pub ul: f32,
    pub vl: f32,
    pub z: f32,
    pub color: [f32; 4],
    pub poly_flags: u32,
    pub u_scale: f32,
    pub v_scale: f32,
    pub texture_alpha: Option<f32>,
    pub fx2: f32,
    pub fy2: f32,
}

/// Groups `RenderLoop::queue_triangles`' real scalar inputs (clippy's
/// `too_many_arguments`, same reasoning as `TileDrawRequest` -- the
/// real per-vertex data is a separate slice parameter, not part of
/// this struct, since it has its own lifetime and variable length).
/// `cache_id` must already be `fix_cache_id`'s own output, matching
/// `TileDrawRequest`'s own contract. `u_scale`/`v_scale` are the real
/// `FTextureInfo::UScale`/`VScale` fields, read fresh from whichever
/// real `FTextureInfo` this specific `DrawTriangles` call received --
/// same real per-bind-freshness reasoning as `TileDrawRequest`'s own.
/// `texture_alpha` is the real `Info.Texture->Alpha` (`None` for a
/// real null `Info.Texture`), same real `Option<f32>` shape as
/// `TileDrawRequest`'s own. `diffuse` is the real `Info.Texture ?
/// Info.Texture->Diffuse : 1.f` (`PrepareGouraudCall:166,171`) --
/// `UTexture::Diffuse`, a real field `TileDrawRequest` has no
/// equivalent of at all (`DrawTile`'s own real color path never reads
/// it). `Option<f32>` for the same real reason `texture_alpha` is:
/// `None` for a real null `Info.Texture`, resolved to `1.0` by
/// `queue_triangles` itself (`.unwrap_or(1.0)`, the real formula's
/// own simpler shape -- no `> 0.f` comparison the way `TextureAlpha`'s
/// own resolution needs, so no separate named pure function the way
/// `resolve_texture_alpha` was worth factoring out for that one).
pub struct TrianglesDrawRequest {
    pub cache_id: u64,
    pub poly_flags: u32,
    pub u_scale: f32,
    pub v_scale: f32,
    pub texture_alpha: Option<f32>,
    pub diffuse: Option<f32>,
}

/// One real texture layer's own per-bind inputs for `ComplexSurface
/// DrawRequest` (the real `SetTexture`'s own per-call fields:
/// `CacheID`/`UScale`/`VScale`/`Pan.X`/`Pan.Y`) -- `cache_id` must
/// already be `fix_cache_id`'s own output, same contract as every
/// other `*DrawRequest`'s own `cache_id` field. `u_scale`/`v_scale`
/// feed `texture_uv_mult`; `pan_x`/`pan_y` feed `texture_uv_pan`
/// (that function's own doc has the real `PanBias` reasoning --
/// `queue_complex_surface` itself supplies the real per-layer
/// constant, `0.0` for diffuse/`-0.5` for light-map/fog-map, not this
/// struct, since it is a property of *which* layer is being bound,
/// not something a real caller chooses per call).
#[derive(Debug, Clone, Copy, Default)]
pub struct ComplexTextureLayer {
    pub cache_id: u64,
    pub u_scale: f32,
    pub v_scale: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

/// Groups `RenderLoop::queue_complex_surface`'s real scalar inputs
/// (clippy's `too_many_arguments`, same reasoning as `TileDrawRequest`/
/// `TrianglesDrawRequest` -- the real per-vertex coords are a separate
/// slice parameter). `diffuse` is always present (the real source's
/// own `check(Surface.Texture)` assertion, `DrawComplex.cpp:60` --
/// every real `DrawComplexSurface` call has a real diffuse `Surface.
/// Texture`, confirmed, not assumed). `light_map`/`fog_map` are
/// `None` for the real `!Surface.LightMap`/`!Surface.FogMap` case
/// (real, common -- most real surfaces have neither or only one).
/// `texture_fields` is `Some((Diffuse, Specular, Alpha))` when the
/// real `Surface.Texture->Texture` is non-null, same real combined-
/// null-check shape `compute_complex_diffuse_info`'s own doc already
/// has the full citation for (not three independent `Option`s).
/// `c_alpha` is the real `BYTE cAlpha` `DrawComplexSurface` itself
/// receives. `x_axis`/`y_axis` are the real `Facet.MapCoords.XAxis`/
/// `YAxis`, already packed as `(axis.X, axis.Y, axis.Z, axis |
/// MapCoords.Origin)` (the real dot-product bias baked into `.w`,
/// `DrawComplex.cpp:193-194`) -- a future `WgpuDrv.cpp` override's own
/// responsibility to compute from the real `FCoords`, not this
/// function's.
pub struct ComplexSurfaceDrawRequest {
    pub diffuse: ComplexTextureLayer,
    pub light_map: Option<ComplexTextureLayer>,
    pub fog_map: Option<ComplexTextureLayer>,
    pub poly_flags: u32,
    pub texture_fields: Option<(f32, f32, f32)>,
    pub c_alpha: u8,
    pub x_axis: [f32; 4],
    pub y_axis: [f32; 4],
}

enum NativePacingRecord {
    Acquire {
        flush_start: u64,
        flush_end: u64,
        acquire_end: u64,
        requested: wgpu::PresentMode,
        configured: Option<wgpu::PresentMode>,
        display_sync: Option<bool>,
        outcome: &'static str,
    },
    Submit {
        start: u64,
        end: u64,
    },
    Present {
        start: u64,
        end: u64,
    },
}

thread_local! {
    static NATIVE_PACING_RECORDS: std::cell::RefCell<Vec<NativePacingRecord>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn native_pacing_enabled() -> bool {
    static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var_os("HP2_NATIVE_PACING").as_deref() == Some(std::ffi::OsStr::new("1"))
    });
    *ENABLED
}

#[cfg(unix)]
fn native_pacing_now_ns() -> u64 {
    #[repr(C)]
    struct Timespec {
        seconds: std::ffi::c_long,
        nanos: std::ffi::c_long,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: std::ffi::c_int, time: *mut Timespec) -> std::ffi::c_int;
    }
    #[cfg(target_os = "macos")]
    const CLOCK_MONOTONIC: std::ffi::c_int = 6;
    #[cfg(not(target_os = "macos"))]
    const CLOCK_MONOTONIC: std::ffi::c_int = 1;
    let mut time = Timespec { seconds: 0, nanos: 0 };
    // SAFETY: the supported Unix hosts use this timespec layout and the pointer
    // remains writable throughout the system call.
    if unsafe { clock_gettime(CLOCK_MONOTONIC, &mut time) } != 0 {
        return 0;
    }
    (time.seconds as u64) * 1_000_000_000 + time.nanos as u64
}

#[cfg(not(unix))]
fn native_pacing_now_ns() -> u64 {
    0
}

/// Flushes opt-in native pacing records after the game loop, outside timed frames.
pub fn flush_native_pacing_records() {
    NATIVE_PACING_RECORDS.with(|records| {
        for record in records.borrow_mut().drain(..) {
            match record {
                NativePacingRecord::Acquire { flush_start, flush_end, acquire_end, requested, configured, display_sync, outcome } =>
                    eprintln!("<HP2_NATIVE_PACING_GPU> kind=acquire flush_start_ns={flush_start} flush_end_ns={flush_end} acquire_end_ns={acquire_end} requested={requested:?} configured={configured:?} display_sync={display_sync:?} outcome={outcome}"),
                NativePacingRecord::Submit { start, end } =>
                    eprintln!("<HP2_NATIVE_PACING_GPU> kind=submit start_ns={start} end_ns={end}"),
                NativePacingRecord::Present { start, end } =>
                    eprintln!("<HP2_NATIVE_PACING_GPU> kind=present start_ns={start} end_ns={end}"),
            }
        }
    });
}

/// `src/shaders/common.wgsl`'s source, concatenated in front of every
/// named shader's own source. WGSL has no `#include`/import mechanism
/// (unlike the GLSL source this crate ports from, which assembles its
/// own shared prelude plus each shader's body into one compilation
/// unit via plain C++ string concatenation) -- this is the direct
/// WGSL-side equivalent of that, one real mechanism used by this
/// crate's own tests (`every_wgsl_shader_parses_and_validates`'s naga
/// validation and the real-GPU pipeline tests) rather than each
/// inventing its own ad hoc concatenation. `common.wgsl` itself has no
/// `@vertex`/`@fragment` entry points and is never passed to this
/// function as `name` -- it is always the prefix, never a standalone
/// shader.
///
/// Test/dev-only, deliberately `#[cfg(test)]`, not a real production
/// API despite reading real shader sources -- this reads from disk via
/// `CARGO_MANIFEST_DIR` at runtime (`include_str!`'s path argument
/// must be a string literal, not a runtime-formatted one, so it can't
/// be used with a parameterized `name` the way this function takes
/// one), which only resolves on a dev machine with the source tree
/// present, not in a shipped game binary. Real production pipeline
/// creation -- not written yet -- needs shader source compiled into
/// the binary (e.g. `concat!(include_str!("shaders/common.wgsl"),
/// include_str!("shaders/simple.wgsl"))` per shader, or a `build.rs`
/// step), a separate mechanism from this one, not yet designed.
#[cfg(test)]
fn shader_source(name: &str) -> String {
    let shader_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/shaders");
    let common = std::fs::read_to_string(format!("{shader_dir}/common.wgsl"))
        .unwrap_or_else(|e| panic!("failed to read {shader_dir}/common.wgsl: {e}"));
    let shader = std::fs::read_to_string(format!("{shader_dir}/{name}.wgsl"))
        .unwrap_or_else(|e| panic!("failed to read {shader_dir}/{name}.wgsl: {e}"));
    format!("{common}\n{shader}")
}

/// Window-surface creation from a C++-owned `SDL_Window*`'s raw view
/// pointer. Only macOS today -- the plan's "Approved deviations" SDL2
/// entry's reasoning applies here too: no `sdl2` crate, so no
/// `raw-window-handle` feature on a crate dependency either; C++ gets
/// the raw `NSView*` itself via `SDL_Metal_CreateView`/
/// `SDL_Metal_GetLayer` (SDL functions, not an `sdl2` crate call) and
/// passes the pointer across FFI, same pattern as every other
/// SDL-touching slice this session.
#[cfg(target_os = "macos")]
pub mod macos {
    use std::ffi::c_void;
    use std::ptr::NonNull;

    pub(super) fn display_sync_enabled(surface: &wgpu::Surface<'_>) -> Option<bool> {
        // SAFETY: the guard keeps the backend surface alive; this only reads
        // the actual retained CAMetalLayer and never destroys or mutates it.
        let metal = unsafe { surface.as_hal::<wgpu::hal::api::Metal>() }?;
        let layer = metal.render_layer().lock();
        Some(layer.displaySyncEnabled())
    }

    /// Commit layer-tree changes before Metal asks the window server for a drawable.
    ///
    /// SDL drives AppKit with a nonblocking event pump rather than NSApplication's
    /// run loop. Its autorelease pools do not commit Core Animation transactions:
    /// the SDL Metal view can still be unattached in the compositor when wgpu
    /// checks the hosting window's occlusion state. Flush after creation and before
    /// acquisition, including resize changes, without changing genuine occlusion.
    /// https://developer.apple.com/documentation/quartzcore/catransaction/flush()
    pub fn flush_pending_layer_changes() {
        use std::ffi::c_char;

        #[link(name = "objc")]
        unsafe extern "C" {
            fn objc_getClass(name: *const c_char) -> *mut c_void;
            fn sel_registerName(name: *const c_char) -> *mut c_void;
            fn objc_msgSend();
            fn objc_autoreleasePoolPush() -> *mut c_void;
            fn objc_autoreleasePoolPop(pool: *mut c_void);
        }
        #[link(name = "QuartzCore", kind = "framework")]
        unsafe extern "C" {}

        thread_local! {
            static FLUSH: (*mut c_void, *mut c_void) = {
                // SAFETY: QuartzCore is linked; both NUL-terminated runtime names
                // identify process-lifetime objects, cached on the transaction's thread.
                unsafe {
                    (objc_getClass(c"CATransaction".as_ptr()), sel_registerName(c"flush".as_ptr()))
                }
            };
        }
        FLUSH.with(|&(class, selector)| {
            // SAFETY: CATransaction's class method flush takes no arguments and
            // returns void. Its implicit transactions belong to the current thread;
            // the application creates/acquires its SDL surface on the main thread.
            // The pool bounds any autoreleased objects made during the commit.
            unsafe {
                let pool = objc_autoreleasePoolPush();
                let flush: unsafe extern "C" fn(*mut c_void, *mut c_void) =
                    std::mem::transmute(objc_msgSend as *const ());
                flush(class, selector);
                objc_autoreleasePoolPop(pool);
            }
        });
    }

    /// Replaces the window-surface half of `WgpuDrv`'s future `Init`
    /// (plan's "Window surface" bullet). `ns_view` is the pointer
    /// `SDL_Metal_CreateView` returns (itself "can be cast directly to
    /// an NSView", per `SDL_metal.h`'s own doc comment) -- C++ calls
    /// `SDL_Metal_CreateView`, not this function, since it owns the
    /// `SDL_Window*` the view is attached to; this function only turns
    /// the resulting raw pointer into a `wgpu::Surface`.
    ///
    /// # Safety
    /// `ns_view` must be a valid, non-null pointer to an `NSView`
    /// (typically a `CAMetalLayer`-backed one from
    /// `SDL_Metal_CreateView`) that outlives the returned `Surface`.
    /// Must be called from the application's main thread: AppKit views
    /// are only safely accessed from there (see
    /// `raw_window_handle::AppKitWindowHandle`'s own doc comment).
    pub unsafe fn create_surface_from_ns_view(
        instance: &wgpu::Instance,
        ns_view: *mut c_void,
    ) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError> {
        let ns_view = NonNull::new(ns_view).expect("ns_view must not be null");
        let raw_window_handle =
            raw_window_handle::RawWindowHandle::AppKit(raw_window_handle::AppKitWindowHandle::new(ns_view));
        let raw_display_handle =
            raw_window_handle::RawDisplayHandle::AppKit(raw_window_handle::AppKitDisplayHandle::new());
        // SAFETY: The caller guarantees main-thread access and a live NSView
        // that outlives the returned surface; the raw handles describe that view.
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(raw_display_handle),
                raw_window_handle,
            })
        }?;
        flush_pending_layer_changes();
        Ok(surface)
    }
}

#[cfg(test)]
mod tests;
