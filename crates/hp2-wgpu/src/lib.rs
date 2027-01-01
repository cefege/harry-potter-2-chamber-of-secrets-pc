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
pub mod native_text;
pub mod text_atlas;
pub mod texture;
pub mod world_scale;
pub mod msaa;
pub mod mipmaps;
mod gpu_timing;

mod cold_trace {
    use std::{cell::RefCell, time::{Duration, Instant}};

    #[derive(Default)]
    struct Stats {
        frame: u32,
        start_ns: u64,
        uploads: u32,
        upload_bytes: usize,
        upload: Duration,
        mipmaps: Duration,
        pipelines: Duration,
        pipeline_count: usize,
    }

    thread_local! {
        static STATS: RefCell<Stats> = RefCell::new(Stats::default());
    }
    static ENABLED: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("HP2_COLD_RENDER_TRACE").is_some());

    pub(super) fn begin_frame() {
        if !*ENABLED { return; }
        let now = super::native_pacing_now_ns();
        STATS.with_borrow_mut(|s| {
            if (1..=128).contains(&s.frame) {
                eprintln!("<HP2_COLD_RENDER> frame={} start_ns={} next_start_ns={} uploads={} upload_bytes={} upload_us={} mip_us={} pipeline_us={} pipelines={}",
                    s.frame - 1, s.start_ns, now, s.uploads, s.upload_bytes, s.upload.as_micros(),
                    s.mipmaps.as_micros(), s.pipelines.as_micros(), s.pipeline_count);
            }
            let frame = s.frame.saturating_add(1);
            *s = Stats { frame, start_ns: now, ..Stats::default() };
        });
    }

    pub(super) fn start() -> Option<Instant> {
        if !*ENABLED { return None; }
        STATS.with_borrow(|s| (1..=128).contains(&s.frame).then(Instant::now))
    }

    pub(super) fn upload(start: Option<Instant>, bytes: usize) {
        if let Some(start) = start {
            STATS.with_borrow_mut(|s| {
                s.uploads += 1;
                s.upload_bytes += bytes;
                s.upload += start.elapsed();
            });
        }
    }

    pub(super) fn mipmaps(start: Option<Instant>) {
        if let Some(start) = start { STATS.with_borrow_mut(|s| s.mipmaps += start.elapsed()); }
    }

    pub(super) fn pipelines(start: Option<Instant>, count: usize) {
        if let Some(start) = start {
            STATS.with_borrow_mut(|s| {
                s.pipelines += start.elapsed();
                s.pipeline_count += count;
            });
        }
    }
}

fn texture_input_fingerprint<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> u64 {
    parts.into_iter().flatten().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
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
        let rank = windows_adapter_rank(
            &info.name,
            info.vendor,
            info.device,
            info.device_type,
            info.backend,
        );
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
    const SOFTWARE_NAMES: [&str; 5] = [
        "basic render driver",
        "llvmpipe",
        "lavapipe",
        "softpipe",
        "swiftshader",
    ];
    let lower = name.to_ascii_lowercase();
    let software = device_type == wgpu::DeviceType::Cpu
        || (vendor == MICROSOFT && device == WARP)
        || SOFTWARE_NAMES
            .iter()
            .any(|software| lower.contains(software));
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
    AdapterRank {
        software,
        device_type,
        backend,
    }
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
        eprintln!("WgpuDrv: requested {choice:?}; compiled backends: {:?}", wgpu::Instance::enabled_backend_features());
        return None;
    }
    let instance = build_instance(choice);
    let surface = match create_surface {
        Some(f) => match f(&instance) {
            Ok(surface) => Some(surface),
            Err(error) => {
                #[cfg(target_family = "wasm")]
                eprintln!("WgpuDrv: browser surface creation failed: {error:?}");
                #[cfg(not(target_family = "wasm"))]
                let _ = error;
                return None;
            }
        },
        None => None,
    };
    let adapter = request_adapter(&instance, surface.as_ref()).await?;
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
    let mut required_features = adapter
        .features()
        .intersection(wgpu::Features::TEXTURE_COMPRESSION_BC);
    if std::env::var_os("HP2_GPU_TIMING").is_some() {
        if adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            required_features |= wgpu::Features::TIMESTAMP_QUERY;
        } else {
            eprintln!("<HP2_GPU> unavailable=timestamp-query-unsupported adapter={}", info.name);
        }
    }
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("hp2-wgpu device"),
            required_limits: adapter_limits.clone(),
            required_features,
            ..Default::default()
        })
        .await
        .ok()?;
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
            Self::Tiles { cache_id, .. } | Self::Triangles { cache_id, .. } =>
                [(Some(*cache_id), 1), (None, 0), (None, 0)],
            Self::Complex { diffuse_cache_id, light_map_cache_id, fog_map_cache_id, .. } =>
                [(Some(*diffuse_cache_id), 2), (*light_map_cache_id, 4), (*fog_map_cache_id, 8)],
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
                    .ok().and_then(|value| value.parse().ok()).unwrap_or(120),
                input_frame: std::env::var("HP2_TEXTURE_TRACE_INPUT_FRAME")
                    .ok().and_then(|value| value.parse().ok()),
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
    fn ensure_capture_initialized(&mut self) {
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
        &self, device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32,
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
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = draw::create_depth_target(device, width, height);
        let poll_result = device.poll(wgpu::PollType::wait_indefinitely());
        let memory_error = pollster::block_on(memory.pop());
        let internal_error = pollster::block_on(internal.pop());
        let validation_error = pollster::block_on(validation.pop());
        if let Err(error) = poll_result { return Err(format!("device poll failed: {error}")); }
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
    pub fn prepare_fullscreen_targets(&self, created: &CreatedDevice, width: u32, height: u32) -> Result<PreparedLogicalTargets, String> {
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
        if ![0, 4, 8, 16].contains(&value) { return Err("anisotropy must be off, 4x, 8x or 16x".into()); }
        self.restore_anisotropy_live(created, value)
    }

    /// Restore an earlier clamp, including legacy values not offered by the UI.
    pub fn restore_anisotropy_live(&mut self, created: &CreatedDevice, value: u16) -> Result<(), String> {
        if value > 16 { return Err("anisotropy exceeds the WGPU limit".into()); }
        if value > 1 && !created.adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING) {
            return Err("anisotropic filtering is unsupported by this adapter".into());
        }
        if self.world_scale_state.is_active() { return Err("world render scope is active".into()); }
        let clamp = value.max(1);
        if self.anisotropy_clamp == clamp { return Ok(()); }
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
        if let Some(e) = memory_error.or(internal_error).or(validation_error) { return Err(format!("anisotropy sampler preparation failed: {e}")); }
        if let Some(mut frame) = self.in_progress.take() {
            let batches = std::mem::take(&mut self.batches);
            dispatch_batches(created, self, &mut frame, batches, true);
            self.in_progress = Some(frame);
        }
        self.samplers = staged;
        self.anisotropy_clamp = clamp;
        Ok(())
    }

    pub fn anisotropy_live(&self) -> u16 { if self.anisotropy_clamp == 1 { 0 } else { self.anisotropy_clamp } }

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
        let mode = match value { 0 => wgpu::PresentMode::Immediate, 1 => wgpu::PresentMode::Fifo, 2 => wgpu::PresentMode::FifoRelaxed, _ => return Err("invalid VSync mode".into()) };
        if self.in_progress.is_some() { return Err("VSync change requires a frame boundary".into()); }
        let surface = created.surface.as_ref().ok_or("WGPU surface unavailable")?;
        if !surface.get_capabilities(&created.adapter).present_modes.contains(&mode) {
            return Err("requested VSync mode is unsupported by the surface".into());
        }
        let (width, height) = self.configured_size.ok_or("surface is not configured")?;
        let previous = self.configured_present_mode.ok_or("surface present mode is unknown")?;
        if previous == mode { return Ok(()); }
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
    fn ensure_sampler(&mut self, device: &wgpu::Device, cache_id: u64) {
        let Some(key) = self.texture_cache.get(cache_id).map(|t| t.sampler_key) else {
            return;
        };
        let anisotropy_clamp = self.anisotropy_clamp;
        self.samplers
            .entry(key)
            .or_insert_with(|| device.create_sampler(&key.descriptor(anisotropy_clamp)));
    }

    /// The sampler `ensure_sampler` created for `cached`.
    fn sampler_for(&self, cached: &texture::CachedTexture) -> &wgpu::Sampler {
        self.samplers
            .get(&cached.sampler_key)
            .expect("dispatch_batches ensures every bound texture's sampler first")
    }

    /// `depth_target`'s view, (re)created when the frame's color target
    /// size changed.
    fn ensure_depth_target(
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
    fn ensure_scene_target(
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
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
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
        self.scene_target
            .as_ref()
            .expect("just ensured above")
            .0
            .clone()
    }

    /// Real `PostProcess_Prog` blit (XOpenGL.cpp:2802-2825): draws
    /// `frame.view` (the scene target) gamma-corrected into `output`.
    /// Gamma and `y_scale` come from the last `set_scene_node` scene,
    /// or 1.0 (no correction) before the first one.
    fn record_post_process(
        &mut self,
        created: &CreatedDevice,
        frame: &mut InProgressFrame,
        output: &wgpu::TextureView,
    ) {
        let uniforms = match self.last_scene.as_ref() {
            Some(scene) => compute_frame_uniforms(scene),
            None => FrameUniforms {
                gamma: 1.0,
                y_scale: 1.0,
                ..bytemuck::Zeroable::zeroed()
            },
        };
        if self.postprocess_uniforms.is_none() {
            self.postprocess_uniforms =
                Some(created.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("hp2-wgpu post-process frame uniforms"),
                    size: std::mem::size_of::<FrameUniforms>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }
        let format = frame.color_format;
        if !matches!(&self.postprocess_pipeline, Some((f, _)) if *f == format) {
            self.postprocess_pipeline = Some((
                format,
                draw::PostProcessPipeline::new(&created.device, format),
            ));
        }
        let buffer = self
            .postprocess_uniforms
            .as_ref()
            .expect("just ensured above");
        created
            .queue
            .write_buffer(buffer, 0, bytemuck::bytes_of(&uniforms));
        let (_, pipeline) = self
            .postprocess_pipeline
            .as_ref()
            .expect("just ensured above");
        pipeline.record_with_viewport(
            &created.device,
            &mut frame.encoder,
            buffer,
            &frame.view,
            output,
            self.present_viewport,
            self.gpu_timing.as_ref().zip(frame.gpu_sample.as_ref()).map(|(timing, sample)| timing.end_writes(sample)),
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
            let _clear_z_pass = frame
                .encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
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

    fn discard_in_progress_frame(&mut self) {
        if let Some(frame) = self.in_progress.take()
            && matches!(&frame.presentable, FramePresentable::Surface(_)) {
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

    /// Real per-tick entry point `UWgpuRenderDevice::Draw2DLine`
    /// calls through `hp2_rs_wgpu_draw_2d_line` (wired, not a future
    /// plan -- an earlier version of this doc said "not wired yet",
    /// true when written, now stale). `p1`/`p2` are raw screen-space
    /// `FVector`-shaped points -- `(pixel X, pixel Y, view-space Z)`,
    /// exactly `Draw2DLine`'s own real `P1`/`P2` parameters
    /// (`DrawSimple.cpp:52`), not already transformed. `fx2`/`fy2` are
    /// the real `Frame->FX2`/`FY2` the actual `Draw2DLine` call site
    /// itself received (`WgpuDrv.cpp`'s own override reads them
    /// straight off its own `Frame` parameter) -- not derived from
    /// `self.last_scene` (the real `rfx2`/`rfy2` computed below
    /// *are* correctly cached that way, matching `UXOpenGLRenderDevice`'s
    /// own real `RFX2`/`RFY2` member fields -- `draw_2d_line_screen_
    /// to_coords`'s own doc has the full real distinction and why an
    /// earlier version of this function wrongly conflated the two).
    /// This function applies the real `Draw2DLine` screen-to-clip
    /// transform itself (`DrawSimple.cpp:80,82`: `Coords = (RFX2 *
    /// P.Z * (P.X - Frame->FX2), RFY2 * P.Z * (P.Y - Frame->FY2),
    /// P.Z)`).
    ///
    /// Drops the draw cleanly (not an error, not a panic) when there
    /// is no frame in progress -- a real condition, not a caller bug:
    /// the engine keeps calling `SetSceneNode`/`Draw*` after a
    /// failed/`Occluded` `Lock` (confirmed by reading this project's
    /// own real `wgpu-smoke.log`, `WgpuDrv: Lock did not begin a
    /// frame` (the wording before the outcome-code rewrite)
    /// immediately followed by a real `SetSceneNode` call on
    /// the very next line), so silently dropping here is the correct,
    /// already-established behavior, not a gap. Also drops cleanly
    /// when no `set_scene_node` call has happened yet this frame
    /// (`self.frame_uniforms_segments` empty -- implies `self.
    /// last_scene` is also `None`, checked explicitly too since the
    /// transform itself needs a real `SceneFrame`, not just a segment
    /// to bind to): `Draw2DLine` called before any real `SetSceneNode`
    /// this session -- `RFX2`/`RFY2` would be undefined, so there is
    /// nothing correct to draw. Tagged with `self.
    /// frame_uniforms_segments.len() - 1` (the *current*, most
    /// recently created segment -- `RenderLoop::frame_uniforms_
    /// segments`'s own doc has the full real bug this fixes), not
    /// drawn with whichever segment happens to be bound when
    /// `unlock_frame` later flushes the queue. `unlock_frame`'s own
    /// flush replays `batches` in real call order (`Batch`'s own doc
    /// has the full reasoning), chunking each batch's own contents
    /// into one `record()` call per `simple.wgsl`'s real `MAX_DRAWS`
    /// capacity worth of lines (matching the real GLSL batcher's own
    /// `Flush(true)`-when-full behavior, `DrawSimple.cpp:68-69` --
    /// not checked here, since how many *other* lines will end up
    /// sharing this call's own batch is not yet known at queue time;
    /// no line is ever lost, unlike an earlier version of this doc
    /// and the flush logic it described, caught on review). Extends
    /// `self.batches`' own last entry when it is already a `Lines`
    /// batch for this same segment, otherwise pushes a new one --
    /// `Batch`'s own doc has the full reasoning for why a segment
    /// change (not just a primitive-kind change) is also a real new-
    /// batch boundary in this port's own design. `line_flags`: the real
    /// `LineFlags` (`draw::RenderState::for_line_flags`).
    #[allow(clippy::too_many_arguments)]
    pub fn queue_line(
        &mut self,
        p1: [f32; 3],
        p2: [f32; 3],
        fx2: f32,
        fy2: f32,
        color: [f32; 4],
        line_flags: u32,
    ) {
        if self.in_progress.is_none() {
            return;
        }
        let Some(scene) = self.last_scene.as_ref() else {
            return;
        };
        let Some(segment) = self.frame_uniforms_segments.len().checked_sub(1) else {
            return;
        };
        let line = QueuedLine {
            p1: draw_2d_line_screen_to_coords(scene, fx2, fy2, p1),
            p2: draw_2d_line_screen_to_coords(scene, fx2, fy2, p2),
            color,
        };
        let state = draw::RenderState::for_line_flags(line_flags);
        match self.batches.last_mut() {
            Some(Batch {
                segment: last_segment,
                state: last_state,
                payload: BatchPayload::Lines(lines),
            }) if *last_segment == segment && *last_state == state => {
                lines.push(line);
            }
            _ => {
                self.batches.push(Batch {
                    segment,
                    state,
                    payload: BatchPayload::Lines(vec![line]),
                });
            }
        }
    }

    /// Real per-tick entry point a future `UWgpuRenderDevice::
    /// DrawTile` override will call through a future `hp2_rs_wgpu_
    /// queue_tile` FFI function -- not wired yet (this crate's own
    /// todo list tracks the remaining FFI/`WgpuDrv.cpp`/real
    /// `FTextureInfo` CacheID-and-palette-extraction wiring as a
    /// separate, following change; this function itself is real,
    /// tested Rust, not a stub). Mirrors `DrawTile`'s own real
    /// pipeline in order (`DrawTile.cpp:24-56`, `SubmitTileBatch`,
    /// `DrawTile.cpp:117-265`, both read in full): looks up `request.
    /// cache_id` in `self.texture_cache` (dropped cleanly, matching
    /// `queue_line`'s own no-frame/no-scene drop convention, if the
    /// real engine ever calls this before the matching real
    /// `SetTexture`-equivalent upload landed -- a real, reachable
    /// transient condition, not a caller bug), computes `UMult`/
    /// `VMult` fresh via `texture::texture_uv_mult` from the cached
    /// texture's own real `width`/`height` and `request`'s own
    /// `u_scale`/`v_scale` (never cached -- `texture_uv_mult`'s own
    /// doc has the full real per-bind-freshness citation), builds the
    /// real quad geometry via `draw::tile_quad_corners`, and the real
    /// `DrawColor`/`DrawFlags` via `draw::compute_tile_draw_color`/
    /// `compute_tile_draw_flags`.
    ///
    /// Known, explicitly scoped gap, not silently pretended away:
    /// does not apply `DrawTile.cpp:206-211`'s real editor-only `Z =
    /// 1.0f` override (`GIsEditor && Frame->Viewport->Actor &&
    /// (Frame->Viewport->IsOrtho() || Abs(Z) <= SMALL_NUMBER)`) --
    /// none of `GIsEditor`/`Viewport->Actor`/`Viewport->IsOrtho()` are
    /// real inputs this function (or any real caller up to this
    /// point in the port) has yet; a future FFI wrapper that has
    /// real access to them would need to apply this itself before
    /// calling in, or this function would need a new explicit
    /// request field for it -- not invented here without a real
    /// caller to thread it from.
    ///
    /// Extends `self.batches`' own last entry when it is already a
    /// `Tiles` batch for this same segment *and* the same `cache_id`,
    /// otherwise pushes a new one -- `Batch`'s own doc has the full
    /// real citation for why a texture change is also a real new-
    /// batch boundary here, matching `SetTexture.cpp:502/515`
    /// directly, not a port-specific simplification.
    pub fn queue_tile(&mut self, request: TileDrawRequest) {
        if self.in_progress.is_none() {
            return;
        }
        let Some(scene) = self.last_scene.as_ref() else {
            return;
        };
        let Some(segment) = self.frame_uniforms_segments.len().checked_sub(1) else {
            return;
        };
        let Some(cached) = self.texture_cache.get(request.cache_id) else {
            return;
        };
        let (rfx2, rfy2) = scene_rfx2_rfy2(scene);
        let (u_mult, v_mult) = texture::texture_uv_mult(
            request.u_scale,
            request.v_scale,
            cached.width,
            cached.height,
        );
        let corners = draw::tile_quad_corners(draw::TileQuadRequest {
            rfx2,
            rfy2,
            fx2: request.fx2,
            fy2: request.fy2,
            x: request.x,
            y: request.y,
            xl: request.xl,
            yl: request.yl,
            u: request.u,
            v: request.v,
            ul: request.ul,
            vl: request.vl,
            z: request.z,
            u_mult,
            v_mult,
        });
        let tile = QueuedTile {
            corners,
            draw_color: draw::compute_tile_draw_color(
                request.color,
                request.poly_flags,
                request.texture_alpha,
            ),
            draw_flags: draw::compute_tile_draw_flags(request.poly_flags),
        };
        // DrawTile passes RemoveOccludeIfSolid=1 (DrawTile.cpp:139).
        let state = draw::RenderState::for_poly_flags(request.poly_flags, true);
        match self.batches.last_mut() {
            Some(Batch {
                segment: last_segment,
                state: last_state,
                payload: BatchPayload::Tiles { cache_id, entries },
            }) if *last_segment == segment
                && *last_state == state
                && *cache_id == request.cache_id =>
            {
                entries.push(tile);
            }
            _ => {
                self.batches.push(Batch {
                    segment,
                    state,
                    payload: BatchPayload::Tiles {
                        cache_id: request.cache_id,
                        entries: vec![tile],
                    },
                });
            }
        }
    }

    /// Real per-tick entry point a future `UWgpuRenderDevice::
    /// Draw2DPoint` override will call through a future `hp2_rs_wgpu_
    /// queue_point` FFI function -- not wired yet (same staged-rollout
    /// reasoning `queue_tile`'s own doc already established: this is
    /// real, tested Rust, not a stub, the FFI/`WgpuDrv.cpp` wiring is
    /// a separate, following change). Mirrors `Draw2DPoint`'s own real
    /// pipeline in order (`DrawSimple.cpp:154-205`, read in full):
    /// `Color.W` forced to `1.0` (`color` here is `[f32; 3]`, same
    /// convention `queue_line`'s own FFI wrapper already established
    /// for `Draw2DLine` -- the real source always overwrites alpha,
    /// so a caller-supplied one could never mean anything), `Z`
    /// resolved via `resolve_point_z` *before* being passed into
    /// `draw::point_quad_corners` (not after -- the real source
    /// applies its own `Z` adjustment before computing any vertex
    /// coordinates, `DrawSimple.cpp:170-173` runs before `:187-198`).
    ///
    /// `fx2`/`fy2` are the real `Frame->FX2`/`FY2` the actual
    /// `Draw2DPoint` call received -- `DrawSimple.cpp:187` reads
    /// `Frame->FX2` directly off its own `Frame` parameter, the exact
    /// same real pattern `Draw2DLine`/`DrawTile` already established
    /// (`draw_2d_line_screen_to_coords`'s own doc has the full real
    /// citation and why this must never be derived from `self.
    /// last_scene` instead). An earlier version of this function did
    /// exactly that wrong derivation (`fx2: scene.fx * 0.5`) -- caught
    /// by re-reading `DrawSimple.cpp:187` against this function's own
    /// first draft before it was ever built, the same real mistake
    /// `6de550c` already fixed once for `Draw2DLine` specifically;
    /// fixed here before landing, not shipped and fixed later.
    ///
    /// Known, explicitly scoped gap, not silently pretended away, same
    /// category `hp2_rs_wgpu_draw_2d_line`'s own doc already names for
    /// lines: the real `HitTesting() ? HitColor : Color` substitution
    /// (`DrawSimple.cpp:166-168`) is not applied. The fixed
    /// `BlendMode = PF_Highlighted` is applied: `for_line_flags` selects
    /// `(One, OneMinusSrcAlpha)` and `SimpleTrianglePipeline` takes that
    /// blend through its color target.
    ///
    /// Extends `self.batches`' own last entry when it is already a
    /// `Points` batch for this same segment, otherwise pushes a new
    /// one -- same real flush-boundary reasoning `Batch`'s own doc
    /// already has (primitive-kind change, confirmed via `Draw2DPoint`'s
    /// own real `SetProgram(Simple_Triangle_Prog)` call site,
    /// `DrawSimple.cpp:162`).
    #[allow(clippy::too_many_arguments)]
    pub fn queue_point(
        &mut self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        z: f32,
        fx2: f32,
        fy2: f32,
        color: [f32; 3],
        line_flags: u32,
    ) {
        if self.in_progress.is_none() {
            return;
        }
        let Some(scene) = self.last_scene.as_ref() else {
            return;
        };
        let Some(segment) = self.frame_uniforms_segments.len().checked_sub(1) else {
            return;
        };
        let (rfx2, rfy2) = scene_rfx2_rfy2(scene);
        let z = resolve_point_z(scene.is_ortho, z);
        let corners = draw::point_quad_corners(draw::PointQuadRequest {
            rfx2,
            rfy2,
            fx2,
            fy2,
            x1,
            y1,
            x2,
            y2,
            z,
        });
        let point = QueuedPoint {
            corners,
            color: [color[0], color[1], color[2], 1.0],
        };
        let state = draw::RenderState::for_line_flags(line_flags);
        self.push_point(segment, state, point);
    }

    /// Real `UXOpenGLRenderDevice::EndFlash`'s own flash overlay
    /// (`DrawSimple.cpp:207-256`), queued as one `Points` quad over the
    /// whole viewport. `color` is `(FlashFog.XYZ, 1 - min(2 * FlashScale.X,
    /// 1))`, computed by the C++ caller, so the alpha is per-quad here,
    /// not forced to 1 like `queue_point`'s. The state is the fixed
    /// `PF_Highlighted` blend with no depth test, the same as XOpenGL's
    /// `BlendMode = PF_Highlighted` / `LineFlags = LINE_Transparent`
    /// (`draw::LINE_TRANSPARENT`; `for_line_flags` reads only depth-cued).
    /// Needs a scene from `SetSceneNode` (`last_scene`), the same way
    /// `queue_point` needs one for its projection; returns `false`
    /// without queueing otherwise. `lock_frame`/`begin_offscreen_frame`
    /// seed the frame's segment from `last_scene`, so a frame that skipped
    /// `DrawWorld` still draws the flash with the projection XOpenGL reuses
    /// from its stored `RProjZ`. Returns `true` only when the quad was queued.
    pub fn queue_end_flash(&mut self, color: [f32; 4]) -> bool {
        if self.in_progress.is_none() {
            return false;
        }
        let Some(scene) = self.last_scene else {
            return false;
        };
        let Some(segment) = self.frame_uniforms_segments.len().checked_sub(1) else {
            return false;
        };
        let (rfx2, rfy2) = scene_rfx2_rfy2(&scene);
        let corners = draw::flash_quad_corners(rfx2, rfy2, scene.fx, scene.fy);
        let state = draw::RenderState::for_line_flags(draw::LINE_TRANSPARENT);
        self.push_point(segment, state, QueuedPoint { corners, color });
        true
    }

    /// Appends `point` to the trailing `Points` batch when its segment and
    /// state match, otherwise starts a new batch. Shared by `queue_point`
    /// and `queue_end_flash`.
    fn push_point(&mut self, segment: usize, state: draw::RenderState, point: QueuedPoint) {
        match self.batches.last_mut() {
            Some(Batch {
                segment: last_segment,
                state: last_state,
                payload: BatchPayload::Points(points),
            }) if *last_segment == segment && *last_state == state => {
                points.push(point);
            }
            _ => {
                self.batches.push(Batch {
                    segment,
                    state,
                    payload: BatchPayload::Points(vec![point]),
                });
            }
        }
    }

    /// Real per-tick entry point a future `UWgpuRenderDevice::
    /// DrawTriangles` override will call through a future `hp2_rs_
    /// wgpu_queue_triangles` FFI function -- not wired yet (same
    /// staged-rollout pattern `queue_tile`/`queue_point`'s own docs
    /// already established). Mirrors `DrawTriangles`/`PrepareGouraud
    /// Call`'s own real pipeline (`DrawGouraud.cpp:68-205`/`285-359`,
    /// both read in full), *after* the real `Indices`/fan validation
    /// and expansion into a flat triangle list -- that part is this
    /// function's own caller's responsibility, not this function's:
    /// the real `Pts: FTransTexture**`/`Indices: _WORD*` indirection
    /// (nullable individual `Pts[i]` pointers, an optional index
    /// buffer selecting between an indexed list and a triangle fan
    /// over `Pts[0..NumPts)`, real out-of-range/null-pointer
    /// validation that silently drops the *whole* call, not just the
    /// bad vertex) is real `FTransTexture*` pointer-dereferencing
    /// work this crate has no access to -- a future `WgpuDrv.cpp`
    /// override does that real resolution itself (mirroring `DrawGouraud.
    /// cpp:303-350`'s own real logic exactly) and calls in with an
    /// already-flat `vertices` slice, the real `BufferVert`-extracted
    /// per-vertex data (`draw::GouraudVertexInput`'s own doc has the
    /// full real field-by-field citation).
    ///
    /// Computes the real, scoped-down `DiffuseInfo`/`DrawColor`/
    /// `DrawFlags` (`PrepareGouraudCall:166-173`): `texture_uv_mult`
    /// for `UMult`/`VMult` (never cached, same real per-bind-
    /// freshness reasoning `queue_tile`'s own doc already
    /// establishes), `resolve_texture_alpha` for the real shared
    /// `TextureAlpha` formula, `compute_tile_draw_flags` for
    /// `DrawFlags` (the same real `GetPolyFlagsAndDrawFlags` function
    /// `SubmitTileBatch` itself calls -- confirmed by direct re-read
    /// that function's own doc already has the full citation for, not
    /// a coincidentally-similar second function).
    ///
    /// Known, explicitly scoped gaps, not silently pretended away,
    /// all confirmed by reading `PrepareGouraudCall` in full, not
    /// assumed from `DrawTriangles`' own simpler entry point alone:
    /// detail textures, macro textures, bump maps, the real `OPT_
    /// HWLighting`/shader-specialization system, `GIsEditor &&
    /// PF_Selected -> DF_Selected`, `NoNearZ`/`SetProjection`
    /// re-invocation, and the real `HitTesting() ? HitColor : (0,0,0,
    /// TextureAlpha)` substitution are not applied -- `gouraud.wgsl`'s
    /// own module doc already names every one of these as a real,
    /// separately scoped, not-yet-ported `#if`-gated GLSL branch, not
    /// an invented scope cut made here.
    ///
    /// Drops cleanly (not a panic), same established conditions as
    /// `queue_tile`: no frame in progress, no `set_scene_node` call
    /// yet this frame, or `request.cache_id` not yet uploaded. Also
    /// drops cleanly on an empty `vertices` slice -- a real
    /// `DrawTriangles` call already guarantees `OutVertexCount >= 3`
    /// before ever reaching this point (`DrawGouraud.cpp:305-306`),
    /// so an empty slice here would mean a caller bug upstream of
    /// this function, not a condition to panic on.
    ///
    /// Extends `self.batches`' own last entry when it is already a
    /// `Triangles` batch for this same segment *and* the same
    /// `cache_id`, otherwise pushes a new one -- same real flush-
    /// boundary reasoning `Batch`'s own doc already has (primitive-
    /// kind change confirmed via `DrawTriangles`' own real
    /// `SetProgram(Gouraud_Prog)` call site, `DrawGouraud.cpp:326`;
    /// texture change confirmed via the same real `SetTexture.cpp:
    /// 502/515` citation already established for tiles -- `Prepare
    /// GouraudCall:170`'s own `SetTexture(DiffuseTextureIndex, ...)`
    /// call is the identical real function, not a different one).
    pub fn queue_triangles(
        &mut self,
        request: TrianglesDrawRequest,
        vertices: &[draw::GouraudVertexInput],
    ) {
        if self.in_progress.is_none() {
            return;
        }
        let Some(segment) = self.frame_uniforms_segments.len().checked_sub(1) else {
            return;
        };
        let Some(cached) = self.texture_cache.get(request.cache_id) else {
            return;
        };
        if vertices.is_empty() {
            return;
        }
        let (u_mult, v_mult) = texture::texture_uv_mult(
            request.u_scale,
            request.v_scale,
            cached.width,
            cached.height,
        );
        let texture_alpha = draw::resolve_texture_alpha(request.texture_alpha);
        let mesh = QueuedTriangleMesh {
            vertices: vertices.to_vec(),
            diffuse_info: [
                u_mult,
                v_mult,
                request.diffuse.unwrap_or(1.0),
                texture_alpha,
            ],
            draw_color: [0.0, 0.0, 0.0, texture_alpha],
            draw_flags: draw::compute_tile_draw_flags(request.poly_flags),
        };
        // DrawGouraud passes RemoveOccludeIfSolid=0 (DrawGouraud.cpp:74).
        let state = draw::RenderState::for_poly_flags(request.poly_flags, false);
        match self.batches.last_mut() {
            Some(Batch {
                segment: last_segment,
                state: last_state,
                payload: BatchPayload::Triangles { cache_id, meshes },
            }) if *last_segment == segment
                && *last_state == state
                && *cache_id == request.cache_id =>
            {
                meshes.push(mesh);
            }
            _ => {
                self.batches.push(Batch {
                    segment,
                    state,
                    payload: BatchPayload::Triangles {
                        cache_id: request.cache_id,
                        meshes: vec![mesh],
                    },
                });
            }
        }
    }

    /// Real per-tick entry point a future `UWgpuRenderDevice::
    /// DrawComplexSurface` override will call through a future
    /// `hp2_rs_wgpu_queue_complex_surface` FFI function -- not wired
    /// yet (same staged-rollout pattern every other `queue_*`
    /// function's own doc already established). Mirrors
    /// `DrawComplexSurface`/`SetTextureHelper`'s own real pipeline
    /// (`DrawComplex.cpp:21-259`, read in full) for the real base
    /// path only (diffuse + light map + fog map -- `complex.wgsl`'s
    /// own module doc already scopes detail/macro/bump/environment/
    /// parallax/distance-fog/editor/multi-pass as real, separately
    /// tracked, not-yet-ported branches, not an invented cut made
    /// here), *after* the real per-polygon fan-triangulation -- that
    /// part is this function's own caller's responsibility, same real
    /// reasoning `queue_triangles`' own doc already establishes for
    /// its own fan/indexed expansion (real `FSavedPoly`/`FTransform*`
    /// pointer-dereferencing work this crate has no access to).
    ///
    /// Computes each present real texture layer's own `UMult`/`VMult`/
    /// `UPan`/`VPan` fresh (`texture_uv_mult`/`texture_uv_pan`, never
    /// cached, same real per-bind-freshness reasoning established for
    /// every other `queue_*` function) with the real per-layer
    /// `PanBias` constant baked in here (`0.0` diffuse, `-0.5` light-
    /// map/fog-map, confirmed against the real five `SetTextureHelper`
    /// call sites, `DrawComplex.cpp:168,175,178`). A real `light_map`/
    /// `fog_map` layer whose own `cache_id` is not yet actually
    /// uploaded (a real, reachable transient condition, same category
    /// `queue_tile`'s own doc already covers for the single-layer
    /// case) degrades to the same real dummy-texture/absent-flag
    /// treatment as a real null `Surface.LightMap`/`FogMap` -- a
    /// deliberate choice, not silently pretended away: the real
    /// source has no equivalent transient-upload-ordering condition
    /// to begin with (a real `FCachedTexture` either exists or the
    /// real engine is already uploading it synchronously), so there
    /// is no single real behavior to match exactly here; failing the
    /// *whole* surface (like a missing diffuse texture does) would
    /// lose strictly more than necessary for what is, in this port,
    /// only a one-frame-transient condition -- rendering the surface
    /// without that one optional layer for this one frame is the
    /// safer, more conservative choice.
    ///
    /// Drops the whole call cleanly (not a panic), same established
    /// conditions as every other `queue_*` function: no frame in
    /// progress, no `set_scene_node` call yet this frame, the real
    /// diffuse texture not yet uploaded (unlike light-map/fog-map,
    /// *not* degradable -- every real `DrawComplexSurface` call has a
    /// real diffuse `Surface.Texture`, confirmed by the real source's
    /// own `check(Surface.Texture)` assertion, so a missing diffuse
    /// cache entry here means the real engine's own `SetTexture`
    /// upload has not reached this `cache_id` yet, the same real
    /// condition `queue_tile`'s own doc already covers), or an empty
    /// `vertices` slice.
    ///
    /// Extends `self.batches`' own last entry when it is already a
    /// `Complex` batch for this same segment *and* all three real
    /// `cache_id`s match (diffuse, and light-map/fog-map including
    /// their own `None`-for-dummy state), otherwise pushes a new one
    /// -- `BatchPayload::Complex`'s own doc has the full real
    /// citation for why all three, not just diffuse, are real batch
    /// boundaries here.
    pub fn queue_complex_surface(
        &mut self,
        request: ComplexSurfaceDrawRequest,
        vertices: &[draw::ComplexVertexInput],
    ) {
        if self.in_progress.is_none() {
            return;
        }
        let Some(segment) = self.frame_uniforms_segments.len().checked_sub(1) else {
            return;
        };
        let Some(diffuse_cached) = self.texture_cache.get(request.diffuse.cache_id) else {
            return;
        };
        if vertices.is_empty() {
            return;
        }
        let (diffuse_u_mult, diffuse_v_mult) = texture::texture_uv_mult(
            request.diffuse.u_scale,
            request.diffuse.v_scale,
            diffuse_cached.width,
            diffuse_cached.height,
        );
        let (diffuse_u_pan, diffuse_v_pan) = texture::texture_uv_pan(
            request.diffuse.pan_x,
            request.diffuse.pan_y,
            0.0,
            request.diffuse.u_scale,
            request.diffuse.v_scale,
        );
        let diffuse_uv = [diffuse_u_mult, diffuse_v_mult, diffuse_u_pan, diffuse_v_pan];

        const LIGHT_FOG_PAN_BIAS: f32 = -0.5;
        const DF_LIGHT_MAP: u32 = 0x0002;
        const DF_FOG_MAP: u32 = 0x0004;
        let mut draw_flags = draw::compute_tile_draw_flags(request.poly_flags);

        let (light_map_uv, light_map_cache_id) = match request.light_map.as_ref() {
            Some(layer) => match self.texture_cache.get(layer.cache_id) {
                Some(cached) => {
                    let (u_mult, v_mult) = texture::texture_uv_mult(
                        layer.u_scale,
                        layer.v_scale,
                        cached.width,
                        cached.height,
                    );
                    let (u_pan, v_pan) = texture::texture_uv_pan(
                        layer.pan_x,
                        layer.pan_y,
                        LIGHT_FOG_PAN_BIAS,
                        layer.u_scale,
                        layer.v_scale,
                    );
                    draw_flags |= DF_LIGHT_MAP;
                    ([u_mult, v_mult, u_pan, v_pan], Some(layer.cache_id))
                }
                None => ([0.0; 4], None),
            },
            None => ([0.0; 4], None),
        };
        let (fog_map_uv, fog_map_cache_id) = match request.fog_map.as_ref() {
            Some(layer) => match self.texture_cache.get(layer.cache_id) {
                Some(cached) => {
                    let (u_mult, v_mult) = texture::texture_uv_mult(
                        layer.u_scale,
                        layer.v_scale,
                        cached.width,
                        cached.height,
                    );
                    let (u_pan, v_pan) = texture::texture_uv_pan(
                        layer.pan_x,
                        layer.pan_y,
                        LIGHT_FOG_PAN_BIAS,
                        layer.u_scale,
                        layer.v_scale,
                    );
                    draw_flags |= DF_FOG_MAP;
                    ([u_mult, v_mult, u_pan, v_pan], Some(layer.cache_id))
                }
                None => ([0.0; 4], None),
            },
            None => ([0.0; 4], None),
        };

        let surface = QueuedComplexSurface {
            vertices: vertices.to_vec(),
            diffuse_uv,
            light_map_uv,
            fog_map_uv,
            diffuse_info: draw::compute_complex_diffuse_info(
                request.texture_fields,
                request.c_alpha,
            ),
            x_axis: request.x_axis,
            y_axis: request.y_axis,
            draw_flags,
        };
        // DrawComplex passes RemoveOccludeIfSolid=0 (DrawComplex.cpp:64).
        let state = draw::RenderState::for_poly_flags(request.poly_flags, false);
        match self.batches.last_mut() {
            Some(Batch {
                segment: last_segment,
                state: last_state,
                payload:
                    BatchPayload::Complex {
                        diffuse_cache_id,
                        light_map_cache_id: last_light_map_cache_id,
                        fog_map_cache_id: last_fog_map_cache_id,
                        surfaces,
                    },
            }) if *last_segment == segment
                && *last_state == state
                && *diffuse_cache_id == request.diffuse.cache_id
                && *last_light_map_cache_id == light_map_cache_id
                && *last_fog_map_cache_id == fog_map_cache_id =>
            {
                surfaces.push(surface);
            }
            _ => {
                self.batches.push(Batch {
                    segment,
                    state,
                    payload: BatchPayload::Complex {
                        diffuse_cache_id: request.diffuse.cache_id,
                        light_map_cache_id,
                        fog_map_cache_id,
                        surfaces: vec![surface],
                    },
                });
            }
        }
    }

    /// Submit before writes that could change pixels read by pending or
    /// already encoded draws. Queue writes precede commands in the next submit.
    fn flush_pending_batches(&mut self, created: &CreatedDevice, reason: &str) {
        if self.batches.is_empty() && self.encoded_texture_reads.is_empty() {
            return;
        }
        let Some(mut frame) = self.in_progress.take() else {
            return;
        };
        let batches = std::mem::take(&mut self.batches);
        dispatch_batches(created, self, &mut frame, batches, false);
        let fresh_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("hp2-wgpu mid-frame flush encoder"),
                });
        let finished_encoder = std::mem::replace(&mut frame.encoder, fresh_encoder);
        if let Some(sample) = frame.gpu_sample.as_mut() { sample.flushes += 1; }
        created
            .queue
            .submit(std::iter::once(finished_encoder.finish()));
        if let Some(trace) = self.texture_trace.as_mut()
            && trace.frame >= trace.start_frame && trace.emitted < 4096
        {
            eprintln!("<HP2_TEXTURE> frame={} submit_reason={}", trace.frame, reason);
            trace.emitted += 1;
        }
        self.encoded_texture_reads.clear();
        self.in_progress = Some(frame);
    }

    /// Drops the per-device texture cache at the renderer's explicit flush
    /// boundary. Drain batches first because they resolve cache IDs at dispatch;
    /// reset the text atlas too because its page pixels were resident in the cache.
    pub fn clear_texture_cache(&mut self, created: &CreatedDevice) {
        self.flush_pending_batches(created, "cache-clear");
        self.texture_cache.clear();
        self.text_atlas.reset();
    }

    fn prepare_texture_overwrite(
        &mut self,
        created: &CreatedDevice,
        cache_id: u64,
        width: u32,
        height: u32,
        bytes: usize,
        format: &str,
        fingerprint: impl FnOnce() -> u64,
        input_hex: impl FnOnce() -> String,
    ) {
        let resident = self.texture_cache.get(cache_id).is_some();
        let encoded = self.encoded_texture_reads.get(&cache_id).copied().unwrap_or(0);
        let pending = if resident {
            self.batches.iter().flat_map(|batch| batch.payload.texture_reads())
                .filter_map(|(id, role)| (id == Some(cache_id)).then_some(role))
                .fold(0, |roles, role| roles | role)
        } else {
            0
        };
        let flush = resident && (pending != 0 || encoded != 0);
        if let Some(trace) = self.texture_trace.as_mut() {
            trace.updates += 1;
            // Bound output for long-running games; each event has its frame-local
            // sequence and reader roles, so resource/update counts can be grouped.
            if trace.frame >= trace.start_frame && trace.emitted < 4096 {
                eprintln!("<HP2_TEXTURE> frame={} update={} cache_id={:#x} resident={} format={} size={}x{} bytes={} input_fnv64={:016x} pending_roles={:#x} encoded_roles={:#x} dirty_reason=not_exposed reason={}",
                    trace.frame, trace.updates, cache_id, resident, format, width, height, bytes,
                    fingerprint(), pending, encoded, if flush { "prior-reader" } else { "no-prior-reader" });
                if trace.input_frame == Some(trace.frame) {
                    eprintln!("<HP2_TEXTURE_INPUT> frame={} update={} cache_id={:#x} format={} size={}x{} bytes={} hex={}",
                        trace.frame, trace.updates, cache_id, format, width, height, bytes, input_hex());
                }
                trace.emitted += 1;
                if trace.emitted == 4096 {
                    eprintln!("<HP2_TEXTURE> trace_limit=4096");
                }
            }
        }
        if flush {
            self.flush_pending_batches(created, "texture-overwrite");
        }
    }

    /// Uploads RGBA8 pixels, submitting prior readers before an overwrite.
    pub fn upload_texture(
        &mut self,
        created: &CreatedDevice,
        cache_id: u64,
        width: u32,
        height: u32,
        rgba8_bytes: &[u8],
        options: texture::TextureOptions,
    ) {
        self.prepare_texture_overwrite(created, cache_id, width, height, rgba8_bytes.len(), "rgba8",
            || texture_input_fingerprint([rgba8_bytes]), || texture_input_hex([rgba8_bytes]));
        let started = cold_trace::start();
        self.texture_cache
            .upload_rgba8(created, cache_id, width, height, rgba8_bytes, options);
        cold_trace::upload(started, rgba8_bytes.len());
    }

    /// Uploads `mips` (a real full `Info.Mips[0..NumMips)` chain) into
    /// `self.texture_cache` under `cache_id` -- thin passthrough to
    /// `texture::TextureCache::upload_compressed` (that method's own
    /// doc, and `texture::create_compressed_gpu_texture`'s own doc,
    /// have the full real contract, including the real `None`-on-
    /// unsupported-hardware case). A real future FFI wrapper calls
    /// this before any `queue_tile`/`queue_complex_surface` call that
    /// references the same `cache_id` can find it, same real ordering
    /// requirement `upload_texture`'s own doc already establishes.
    /// Prior readers are submitted before the update. Returns whether the upload actually
    /// happened -- unlike `upload_texture`, this one has a real
    /// failure mode (`upload_compressed` can return `None`), so unlike
    /// that method this one does not discard its own callee's result
    /// (caught on review before landing: an earlier version of this
    /// method returned `()` the same way `upload_texture` does, which
    /// would have silently told a real FFI caller "uploaded" even when
    /// the real device lacks `Features::TEXTURE_COMPRESSION_BC` and
    /// nothing was actually cached).
    pub fn upload_compressed_texture(
        &mut self,
        created: &CreatedDevice,
        cache_id: u64,
        width: u32,
        height: u32,
        mips: &[texture::CompressedMipLevel<'_>],
        options: texture::TextureOptions,
    ) -> bool {
        let bytes = if self.texture_trace.is_some() {
            mips.iter().map(|mip| mip.data.len()).sum()
        } else {
            0
        };
        self.prepare_texture_overwrite(created, cache_id, width, height, bytes, "bc1",
            || texture_input_fingerprint(mips.iter().map(|mip| mip.data)),
            || texture_input_hex(mips.iter().map(|mip| mip.data)));
        let started = cold_trace::start();
        let uploaded = self.texture_cache
            .upload_compressed(created, cache_id, width, height, mips, options)
            .is_some();
        if started.is_some() {
            cold_trace::upload(started, mips.iter().map(|mip| mip.data.len()).sum());
        }
        uploaded
    }

    /// Real `SetTexture.cpp:502`'s own fast-path bailout check, the
    /// caller-facing half: lets a future FFI wrapper skip the real
    /// (potentially expensive -- P8-palette expansion, format
    /// conversion) texture-data extraction work entirely when
    /// `cache_id` is already resident, the same real condition that
    /// lets `SetTexture` itself return immediately without reaching
    /// its own `UploadTexture` call. Does not detect staleness
    /// (`IsTextureDataStale`'s own real counterpart) -- a resident
    /// `cache_id` is always treated as still fresh; re-upload of an
    /// already-cached, realtime-changing texture is `TextureCache`'s
    /// own separately tracked, not-yet-done item (that struct's own
    /// doc has the full reasoning).
    pub fn is_texture_cached(&self, cache_id: u64) -> bool {
        self.texture_cache.get(cache_id).is_some()
    }

    /// Real per-tick entry point `UWgpuRenderDevice::SetSceneNode`
    /// calls through `hp2_rs_wgpu_set_scene_node` (wired, not a
    /// future plan -- an earlier version of this doc said "not wired
    /// to any FFI function or C++ call site yet", true when written,
    /// now stale). Computes `FrameUniforms` from `scene` and appends
    /// a *new* real segment buffer (`RenderLoop::frame_uniforms_
    /// segments`'s own doc has the full real bug this fixes and why a
    /// small buffer per segment, not dynamic offsets) -- every call
    /// gets its own buffer, never reusing a previous one, so later
    /// `queue_line`/`queue_tile` calls this same real frame correctly
    /// bind the matrices that were actually current when each was
    /// queued, not whatever `SetSceneNode` call happened to run last.
    /// Unlike the real GLSL source's own change-detection
    /// (`StoredGamma != ...`, `StoredOrthoFX != ...`, etc.,
    /// `SetSceneNode`'s own early-out when nothing relevant changed),
    /// this always recomputes and always writes -- a known, non-
    /// urgent performance gap (one extra small buffer allocation per
    /// call even when nothing relevant changed), not a correctness
    /// one.
    pub fn set_scene_node(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneFrame,
    ) {
        let uniforms = compute_frame_uniforms(scene);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hp2-wgpu frame uniforms segment"),
            size: std::mem::size_of::<FrameUniforms>() as u64,
            // COPY_SRC: lets this crate's own
            // set_scene_node_creates_and_writes_a_real_uniform_buffer
            // test (and any future debug-readback tooling) copy this
            // buffer's real contents out for verification --
            // negligible cost on a 528-byte buffer, and an earlier
            // version without it made that test's own
            // copy_buffer_to_buffer call fail wgpu's real validation
            // (confirmed by actually running it, not assumed: "Usage
            // flags ... do not contain required usage flags
            // BufferUsages(COPY_SRC)").
            usage: wgpu::BufferUsages::UNIFORM
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        // FrameUniforms now derives bytemuck::Pod/Zeroable (this
        // struct's own doc has the real reasoning) -- bytemuck::
        // bytes_of is the compile-time-checked replacement for an
        // earlier version's hand-rolled unsafe raw-pointer
        // reinterpretation (caught on review).
        let bytes = bytemuck::bytes_of(&uniforms);
        queue.write_buffer(&buffer, 0, bytes);
        self.frame_uniforms_segments.push(buffer);
        self.last_scene = Some(*scene);
    }

    /// How many segments the current (or most recently cleared) frame
    /// holds: the frame-start seed (when `last_scene` existed) plus every
    /// `set_scene_node` call since the last `lock_frame`/
    /// `begin_offscreen_frame`. `0` only when neither happened.
    pub fn frame_uniforms_segment_count(&self) -> usize {
        self.frame_uniforms_segments.len()
    }

    /// The segment buffer at `index` (`0`-based) for the current (or most
    /// recently cleared) frame. When `last_scene` existed at frame start,
    /// index 0 is the frame-start seed from `lock_frame`/
    /// `begin_offscreen_frame`, and the first real `set_scene_node` call
    /// is index 1. `None` if `index` is out of range -- real callers
    /// (tests, future debug-readback tooling) need to handle that, not
    /// assume a given segment exists.
    pub fn frame_uniforms_segment(&self, index: usize) -> Option<&wgpu::Buffer> {
        self.frame_uniforms_segments.get(index)
    }
}

/// Exact byte-for-byte mirror of `common.wgsl`'s `FrameUniforms` struct
/// (`@group(0) @binding(0)`, shared by every shader) -- 8 `mat4x4<f32>`
/// fields (each `glam::Mat4`: `#[repr(C)]`, 4 consecutive `Vec4`
/// columns, 16-byte aligned, confirmed against glam's own source
/// before relying on it, not assumed) followed by 4 `f32` fields.
/// `#[repr(C)]` with no explicit padding needed: 8*64 = 512 bytes
/// already a multiple of 16, so the four trailing `f32`s need no
/// alignment padding either before or after themselves or the struct
/// as a whole (528 bytes total, still a multiple of 16) -- checked
/// against WGSL's own uniform-address-space layout rules, not
/// assumed identical to Rust's own default `#[repr(C)]` rules by
/// coincidence.
///
/// Derives `bytemuck::Pod`/`Zeroable` (glam's own `bytemuck` feature
/// flag, verified real and exactly named that before enabling it, not
/// assumed from the dependency name alone -- `glam::Mat4: bytemuck::
/// Pod` compiles under it) rather than hand-rolling an `unsafe {
/// std::slice::from_raw_parts(...) }` byte reinterpretation the way
/// an earlier version of `RenderLoop::set_scene_node` did (caught on
/// review): `Copy` alone, which that version relied on, does not rule
/// out padding bytes -- reading them through a `&[u8]` would be real
/// UB if they ever existed, and nothing in a plain `Copy` bound
/// enforces that they don't. `bytemuck`'s `Pod` derive rejects a
/// padded layout at compile time instead of relying on a doc comment
/// asserting there is none.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FrameUniforms {
    pub proj_mat: glam::Mat4,
    pub view_mat: glam::Mat4,
    pub model_mat: glam::Mat4,
    pub modelview_mat: glam::Mat4,
    pub modelviewproj_mat: glam::Mat4,
    /// Not yet populated by `compute_frame_uniforms` -- shadow mapping
    /// is a separate, unexamined subsystem (no real GLSL source read
    /// yet for where/how `LightSpaceMat` -- if that is even its real
    /// name, not assumed -- gets built). Always `Mat4::IDENTITY` here
    /// until that subsystem is actually read and ported; stated
    /// honestly rather than silently wrong.
    pub light_space_mat: glam::Mat4,
    pub frame_coords: glam::Mat4,
    pub frame_uncoords: glam::Mat4,
    pub gamma: f32,
    pub light_map_intensity: f32,
    pub light_color_intensity: f32,
    pub y_scale: f32,
}

/// FFI input for `compute_frame_uniforms`, carrying exactly the real
/// `FSceneNode`/engine-state fields `XOpenGL.cpp`'s own
/// `SetSceneNode`/`SetOrthoProjection`/`SetProjection`/`UpdateCoords`
/// read (`HarryPotter2/Unreal/Engine/Inc/UnRender.h`'s real
/// `FSceneNode` struct, confirmed field-by-field, not guessed).
/// `gamma`/`light_color_intensity`/`light_map_intensity` are plain
/// `f32` inputs, not computed here: the real values come from
/// `UXOpenGLRenderDevice::GetViewportGamma`/`ActorXBlending`/
/// `OneXBlending`, which are config/engine-state reads with no
/// graphics-math content -- C++'s own job to read and pass in, not a
/// reason to cross the FFI boundary with a `UViewport*`/`AActor*`
/// pointer. `y_scale` is not a field here at all: the real source's
/// own branch for it (`XOPENGL_WGL && !OLDUNREAL_WINXP`, the DXGI
/// interop swapchain row-order fix) is Windows-GL-specific and
/// unreachable on this macOS-first wgpu driver, so
/// `compute_frame_uniforms` hardcodes the real source's own `#else`
/// value, `1.0`, unconditionally.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneFrame {
    pub coords_origin: [f32; 3],
    pub coords_x_axis: [f32; 3],
    pub coords_y_axis: [f32; 3],
    pub coords_z_axis: [f32; 3],
    pub uncoords_origin: [f32; 3],
    pub uncoords_x_axis: [f32; 3],
    pub uncoords_y_axis: [f32; 3],
    pub uncoords_z_axis: [f32; 3],
    /// `Frame->FX`/`Frame->FY` -- floating-point frame width/height,
    /// not `Viewport->SizeX`/`SizeY` (a real, already-established
    /// distinction elsewhere in this crate's own `Lock`/HiDPI fix).
    pub fx: f32,
    pub fy: f32,
    /// `Frame->EffectiveFovAngle`, read only on the perspective path.
    pub effective_fov_angle: f32,
    /// `Viewport->Actor->FovAngle`, read only on the ortho path
    /// (`SetOrthoProjection`'s own real source reads the raw actor
    /// FOV, not `EffectiveFovAngle`, for its `RProjZ` -- a real,
    /// deliberate difference between the two paths, not an oversight
    /// to unify).
    pub viewport_fov_angle: f32,
    /// `Frame->Viewport->IsOrtho()`.
    pub is_ortho: bool,
    /// `GIsEditor && Frame->Viewport->Actor->RendMap == REN_Wire` --
    /// selects the real source's wireframe-editor `zFar` (131072)
    /// over the normal one (65336).
    pub is_wireframe_zfar: bool,
    /// Multiplier for the normal perspective far plane (1.0 preserves stock).
    pub far_plane_scale: f32,
    pub gamma: f32,
    pub light_color_intensity: f32,
    pub light_map_intensity: f32,
}

/// `zNear` for the perspective (non-ortho) path, matching the real
/// source's `SetProjection(Frame, 0)` as called from `SetSceneNode`
/// (`XOpenGL.cpp:1685`): with neither `UNREAL_TOURNAMENT_OLDUNREAL`
/// nor `bNearZ` set, `zNear` is `1.0f`. `UNREAL_TOURNAMENT_OLDUNREAL`
/// is not defined anywhere in this tree (checked by grep), so only
/// the `1.0` branch exists here.
///
/// KNOWN PARITY GAP: `ThirdParty/XOpenGLDrv/Src/DrawGouraud.cpp:157`
/// calls `SetProjection(Frame, 1)` mid-frame when `NoNearZ` and
/// FOV/FX/FY changed or `!StoredbNearZ`, which sets `zNear` to `0.7`
/// and rewrites the persisted `modelviewprojMat` that XOpenGL's
/// EndFlash quad reads. This crate does not mirror that path.
const PERSPECTIVE_Z_NEAR: f32 = 1.0;

/// Real source's two `zFar` values (`XOpenGL.cpp`'s own `SetOrthoProjection`/
/// `SetProjection`, identical ternary in both).
const Z_FAR_NORMAL: f32 = 65336.0;
const Z_FAR_WIREFRAME: f32 = 131072.0;

/// Replaces the matrix-math half of `UXOpenGLRenderDevice::
/// SetSceneNode`/`SetOrthoProjection`/`SetProjection`/`UpdateCoords`
/// (not yet wired into any FFI call or `WgpuDrv.cpp` override -- see
/// this crate's own module doc, "real draw-call forwarding" item).
/// Pure function, no GPU/device access: `scene`'s values in, a fully
/// populated `FrameUniforms` out, independently testable without an
/// adapter.
///
/// Uses `glam::camera::rh::proj::directx` for both the ortho and
/// frustum matrices, not `vulkan` or `opengl`: `directx` is the
/// module glam itself documents with `#[doc(alias = "webgpu")]` --
/// right-handed,
/// Z range `[0, 1]`, Y-up -- matching the real source's own GLM
/// convention exactly except for the Z range (confirmed no
/// `GLM_FORCE_LEFT_HANDED`/`GLM_FORCE_DEPTH_ZERO_TO_ONE` define
/// anywhere in `ThirdParty/XOpenGLDrv/glm/`, so the real `glm::
/// frustum`/`glm::ortho` calls are GLM's default right-handed, Z
/// range `[-1, 1]` -- the one difference this function's whole job is
/// to correct, per `simple.wgsl`'s own depth-range-contract note).
/// `vulkan` was rejected: it additionally flips Y in clip space, a
/// Vulkan-specific quirk WebGPU does not share at the API level.
///
/// View matrix is the real source's own fixed `glm::scale(mat4(1),
/// vec3(1,-1,-1))` (`XOpenGL.cpp`'s `Init`, set once, never
/// recomputed per frame); model matrix is always identity, matching
/// the real source exactly (never set to anything else anywhere it
/// was read).
pub fn compute_frame_uniforms(scene: &SceneFrame) -> FrameUniforms {
    let view_mat = glam::Mat4::from_scale(glam::Vec3::new(1.0, -1.0, -1.0));
    let model_mat = glam::Mat4::IDENTITY;

    let z_far = if scene.is_wireframe_zfar {
        Z_FAR_WIREFRAME
    } else if scene.is_ortho {
        Z_FAR_NORMAL
    } else {
        Z_FAR_NORMAL * scene.far_plane_scale
    };
    let aspect = scene.fy / scene.fx;

    let proj_mat = if scene.is_ortho {
        let r_proj_z = (scene.viewport_fov_angle * std::f32::consts::PI / 360.0).tan();
        glam::camera::rh::proj::directx::orthographic(
            -r_proj_z,
            r_proj_z,
            -aspect * r_proj_z,
            aspect * r_proj_z,
            -z_far,
            z_far,
        )
    } else {
        let r_proj_z = (scene.effective_fov_angle * std::f32::consts::PI / 360.0).tan();
        let z_near = PERSPECTIVE_Z_NEAR;
        glam::camera::rh::proj::directx::frustum(
            -r_proj_z * z_near,
            r_proj_z * z_near,
            -aspect * r_proj_z * z_near,
            aspect * r_proj_z * z_near,
            z_near,
            z_far,
        )
    };

    let modelview_mat = view_mat * model_mat;
    let modelviewproj_mat = proj_mat * modelview_mat;

    // UpdateCoords: FrameCoords[i]/FrameUncoords[i] are glm columns,
    // i.e. mat4::from_cols in glam's own column-major convention --
    // not rows, matching `glm::mat4`'s own real layout.
    let frame_coords = glam::Mat4::from_cols(
        glam::Vec3::from(scene.coords_origin).extend(0.0),
        glam::Vec3::from(scene.coords_x_axis).extend(0.0),
        glam::Vec3::from(scene.coords_y_axis).extend(0.0),
        glam::Vec3::from(scene.coords_z_axis).extend(0.0),
    );
    let frame_uncoords = glam::Mat4::from_cols(
        glam::Vec3::from(scene.uncoords_origin).extend(0.0),
        glam::Vec3::from(scene.uncoords_x_axis).extend(0.0),
        glam::Vec3::from(scene.uncoords_y_axis).extend(0.0),
        glam::Vec3::from(scene.uncoords_z_axis).extend(0.0),
    );

    FrameUniforms {
        proj_mat,
        view_mat,
        model_mat,
        modelview_mat,
        modelviewproj_mat,
        light_space_mat: glam::Mat4::IDENTITY,
        frame_coords,
        frame_uncoords,
        gamma: scene.gamma,
        light_map_intensity: scene.light_map_intensity,
        light_color_intensity: scene.light_color_intensity,
        y_scale: 1.0,
    }
}

/// Shared real `RFX2`/`RFY2` derivation (`XOpenGL.cpp:1821-1823`
/// ortho / `1868-1870` perspective -- both branches compute them the
/// same way from their own `RProjZ`/`Aspect`, matching
/// `compute_frame_uniforms`'s own `r_proj_z`/`aspect` derivation
/// exactly), factored out of `draw_2d_line_screen_to_coords` so
/// `queue_tile`'s own real quad-corner geometry can reuse the exact
/// same real per-segment values rather than duplicating the formula
/// -- both real call shapes (`Draw2DLine`'s two endpoints, `DrawTile`'s
/// four corners) apply the identical `RFX2 * Z * (coord - FX2)`
/// transform using the same cached-per-`SetSceneNode` `RFX2`/`RFY2`.
fn scene_rfx2_rfy2(scene: &SceneFrame) -> (f32, f32) {
    let aspect = scene.fy / scene.fx;
    let r_proj_z = if scene.is_ortho {
        (scene.viewport_fov_angle * std::f32::consts::PI / 360.0).tan()
    } else {
        (scene.effective_fov_angle * std::f32::consts::PI / 360.0).tan()
    };
    (
        2.0 * r_proj_z / scene.fx,
        2.0 * r_proj_z * aspect / scene.fy,
    )
}

/// Real `Draw2DLine`/`Draw2DPoint`/`Draw2DClippedLine`'s own shared
/// screen-to-clip transform (`DrawSimple.cpp:80,82` for `Draw2DLine`
/// itself; `187-197` for `Draw2DClippedLine`, same formula with a
/// constant 0.5px inset rather than a per-call parameter -- that
/// variant is not implemented by this function, only the plain
/// `Draw2DLine` shape). `p` is `(pixel X, pixel Y, view-space Z)`,
/// exactly `Draw2DLine`'s own real `P1`/`P2` `FVector` parameters.
///
/// `RFX2`/`RFY2` (`XOpenGL.cpp:1821-1823` ortho / `1868-1870`
/// perspective -- both branches compute them the same way from their
/// own `RProjZ`/`Aspect`, matching `compute_frame_uniforms`'s own
/// `r_proj_z`/`aspect` derivation exactly, not duplicated with a
/// different formula, now shared via `scene_rfx2_rfy2` above) are
/// real `UXOpenGLRenderDevice` *member* fields, cached once per
/// `SetSceneNode` and reused by every `Draw2DLine` call that frame --
/// `scene` (the caller's own cached `self.last_scene`) is the right
/// source for those two specifically.
///
/// `fx2`/`fy2` are different: the real source reads them fresh off
/// `Frame->FX2`/`FY2` (`UnCamera.cpp:351-352`: `FX2 = FX * 0.5f`, `FY2
/// = FY * 0.5f`) on the *`FSceneNode` `Draw2DLine` itself received*
/// (`DrawSimple.cpp:80,82`), not from any `UXOpenGLRenderDevice`
/// member field -- nothing in the real source guarantees that frame
/// is the same one the last `SetSceneNode` call used. An earlier
/// version of this function derived `fx2`/`fy2` from `scene.fx`/`fy`
/// internally (the same cached scene `rfx2`/`rfy2` come from),
/// silently assuming the two always coincide -- a real, unstated
/// assumption, caught on review, not something the real source
/// itself relies on or guarantees. Callers must pass the real `Frame->
/// FX2`/`FY2` from the actual `Draw2DLine` call site (`WgpuDrv.cpp`'s
/// own override reads them directly off its own `Frame` parameter),
/// not derive them from whatever scene happens to be cached.
pub fn draw_2d_line_screen_to_coords(
    scene: &SceneFrame,
    fx2: f32,
    fy2: f32,
    p: [f32; 3],
) -> [f32; 3] {
    let (rfx2, rfy2) = scene_rfx2_rfy2(scene);
    [rfx2 * p[2] * (p[0] - fx2), rfy2 * p[2] * (p[1] - fy2), p[2]]
}

/// Real `Draw2DPoint`'s own Z adjustment (`DrawSimple.cpp:170-173`:
/// `if (Frame->Viewport->IsOrtho()) Z = 1.f; else if (Z < 0.f) Z =
/// -Z;`), applied *before* `draw::point_quad_corners`'s own per-
/// corner transform -- a real, separate step `Draw2DLine`'s own
/// formula has no equivalent of at all (confirmed by direct re-read
/// of both functions, not assumed symmetric). `is_ortho` is `scene.
/// is_ortho` (the real `Frame->Viewport->IsOrtho()` value `SetSceneNode`
/// already cached for this segment, same source `draw_2d_line_screen_
/// to_coords`'s own ortho/perspective branch uses).
fn resolve_point_z(is_ortho: bool, z: f32) -> f32 {
    if is_ortho {
        1.0
    } else if z < 0.0 {
        -z
    } else {
        z
    }
}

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
    if let Some((format, color_space)) = hdr_surface(&capabilities, loop_state.hdr, loop_state.srgb_framebuffer) {
        config.format = format;
        config.color_space = color_space;
    } else if let Some(format) = surface_color_format(&capabilities.formats, loop_state.srgb_framebuffer) {
        config.format = format;
    }
    // Capture reads the presented surface texture back, which needs COPY_SRC
    // on swapchain textures, requested only when capture is active and the
    // surface supports it.
    if loop_state
        .capture
        .as_ref()
        .is_some_and(capture::FrameCapture::is_enabled)
        && capabilities.usages.contains(wgpu::TextureUsages::COPY_SRC)
    {
        config.usage |= wgpu::TextureUsages::COPY_SRC;
    }
    surface.configure(&created.device, &config);
    loop_state.configured_size = Some((width, height));
    loop_state.configured_present_mode = Some(present_mode);
    Ok(())
}
fn configure_surface_checked(created: &CreatedDevice, renderer: &mut RenderLoop, width: u32, height: u32, mode: wgpu::PresentMode) -> Result<(), String> {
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
    if let Some(e) = memory_error.or(internal_error).or(validation_error) { return Err(format!("surface configuration failed: {e}")); }
    Ok(())
}

/// Configure a startup surface without silently falling back to another mode.
pub fn configure_surface_for_vsync_strict(created: &CreatedDevice, renderer: &mut RenderLoop, width: u32, height: u32, value: u8) -> Result<(), String> {
    let mode = match value { 0 => wgpu::PresentMode::Immediate, 1 => wgpu::PresentMode::Fifo, 2 => wgpu::PresentMode::FifoRelaxed, _ => return Err("invalid VSync mode".into()) };
    if renderer.in_progress.is_some() { return Err("surface configuration requires a frame boundary".into()); }
    let surface = created.surface.as_ref().ok_or("WGPU surface unavailable")?;
    if !surface.get_capabilities(&created.adapter).present_modes.contains(&mode) { return Err("requested VSync mode is unsupported by the surface".into()); }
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

enum NativePacingRecord {
    Acquire {
        flush_start: u64, flush_end: u64, acquire_end: u64,
        requested: wgpu::PresentMode, configured: Option<wgpu::PresentMode>,
        display_sync: Option<bool>, outcome: &'static str,
    },
    Submit { start: u64, end: u64 },
    Present { start: u64, end: u64 },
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
    struct Timespec { seconds: std::ffi::c_long, nanos: std::ffi::c_long }
    unsafe extern "C" { fn clock_gettime(clock: std::ffi::c_int, time: *mut Timespec) -> std::ffi::c_int; }
    #[cfg(target_os = "macos")]
    const CLOCK_MONOTONIC: std::ffi::c_int = 6;
    #[cfg(not(target_os = "macos"))]
    const CLOCK_MONOTONIC: std::ffi::c_int = 1;
    let mut time = Timespec { seconds: 0, nanos: 0 };
    // SAFETY: the supported Unix hosts use this timespec layout and the pointer
    // remains writable throughout the system call.
    if unsafe { clock_gettime(CLOCK_MONOTONIC, &mut time) } != 0 { return 0; }
    (time.seconds as u64) * 1_000_000_000 + time.nanos as u64
}

#[cfg(not(unix))]
fn native_pacing_now_ns() -> u64 { 0 }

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

/// Replaces the per-frame-begin half of `UWgpuRenderDevice::Lock`
/// (plan's still-open "real draw-call forwarding" item's first piece:
/// nothing is drawn by this function itself, but it is the real
/// per-tick entry point any future draw-call forwarding will record
/// into). Reconfigures the surface only when `width`/`height` differ
/// from the last configured size (`loop_state.configured_size`) --
/// cheap on every other call, including every call at a steady
/// resolution, which is the common case. Begins a render pass that
/// clears to `clear_color` and records nothing else; the pass is
/// ended (not `unlock_frame`'s concern -- `begin_render_pass` returning
/// a pass borrowing `encoder` would make storing both in
/// `InProgressFrame` a self-referential-struct problem) before this
/// function returns, so a draw-call forwarder landing later will need
/// its own render pass, not this clear pass still open.
///
/// `Outdated` additionally clears `loop_state.configured_size`, so the
/// *next* `lock_frame` call reconfigures rather than repeating the
/// same stale configuration -- `Surface::get_current_texture`'s own
/// doc says exactly that ("Call Surface::configure() and try again")
/// for this code.
///
/// Fails (and leaves `loop_state.in_progress` untouched, i.e. `None`
/// or whatever a previous successful `lock_frame` left it as) on a
/// non-`None` surface whose format/present-mode list is empty, or on
/// `get_current_texture` returning anything other than `Success`/
/// `Suboptimal` -- see `FrameOutcome`'s own doc for what each code
/// means. Every outcome is tallied into `loop_state.counts()`.
pub fn lock_frame(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    clear_color: wgpu::Color,
    present_mode: wgpu::PresentMode,
) -> FrameOutcome {
    loop_state.discard_in_progress_frame();
    // Cleared here, regardless of this call's own outcome below --
    // segments/queued draws are strictly per-frame (RenderLoop::
    // frame_uniforms_segments's own doc has the full real reasoning),
    // so a stale leftover from a frame whose own unlock_frame was
    // never reached (e.g. a skipped Unlock) must never leak into the
    // next one.
    loop_state.frame_uniforms_segments.clear();
    loop_state.batches.clear();
    // XOpenGL reuses the last SetSceneNode projection for 2D draws in frames
    // that never call it (modelviewprojMat, XOpenGL.cpp:1832/1879). Seed the
    // frame's segment from last_scene so those draws are not dropped.
    if let Some(scene) = loop_state.last_scene {
        loop_state.set_scene_node(&created.device, &created.queue, &scene);
    }
    loop_state.present_viewport = None;
    let Some(surface) = created.surface.as_ref() else {
        loop_state.counts.other_failure += 1;
        return FrameOutcome::NoSurface;
    };
    if let Err(error) = configure_surface(created, loop_state, width, height, present_mode) {
        loop_state.counts.other_failure += 1;
        return match error {
            SurfaceConfigureError::NoSurface => FrameOutcome::NoSurface,
            SurfaceConfigureError::NoDefaultConfig => FrameOutcome::NoDefaultConfig,
        };
    }
    let pacing = native_pacing_enabled();
    #[cfg(target_os = "macos")]
    let display_sync = if pacing { macos::display_sync_enabled(surface) } else { None };
    #[cfg(not(target_os = "macos"))]
    let display_sync = None;
    let flush_start = if pacing { native_pacing_now_ns() } else { 0 };
    #[cfg(target_os = "macos")]
    macos::flush_pending_layer_changes();
    let flush_end = if pacing { native_pacing_now_ns() } else { 0 };
    let acquired = surface.get_current_texture();
    if pacing {
        let acquire_end = native_pacing_now_ns();
        let outcome = match &acquired {
            wgpu::CurrentSurfaceTexture::Success(_) => "success",
            wgpu::CurrentSurfaceTexture::Suboptimal(_) => "suboptimal",
            wgpu::CurrentSurfaceTexture::Timeout => "timeout",
            wgpu::CurrentSurfaceTexture::Occluded => "occluded",
            wgpu::CurrentSurfaceTexture::Outdated => "outdated",
            wgpu::CurrentSurfaceTexture::Lost => "lost",
            wgpu::CurrentSurfaceTexture::Validation => "validation",
        };
        NATIVE_PACING_RECORDS.with(|records| records.borrow_mut().push(NativePacingRecord::Acquire {
            flush_start, flush_end, acquire_end, requested: present_mode,
            configured: loop_state.configured_present_mode, display_sync, outcome,
        }));
    }
    let (texture, is_suboptimal) = match acquired {
        wgpu::CurrentSurfaceTexture::Success(texture) => (texture, false),
        wgpu::CurrentSurfaceTexture::Suboptimal(texture) => (texture, true),
        wgpu::CurrentSurfaceTexture::Timeout => {
            loop_state.counts.other_failure += 1;
            return FrameOutcome::Timeout;
        }
        wgpu::CurrentSurfaceTexture::Occluded => {
            loop_state.counts.occluded += 1;
            // ReadPixels is also used by ordinary cutscene screenshot
            // commands. Keep its completed scene independent of window
            // visibility and of optional capture/report configuration.
            if let Some(format) = surface_color_format(
                &surface.get_capabilities(&created.adapter).formats,
                loop_state.srgb_framebuffer,
            ) {
                begin_capture_only_frame(created, loop_state, width, height, format, clear_color);
            }
            return FrameOutcome::Occluded;
        }
        wgpu::CurrentSurfaceTexture::Outdated => {
            loop_state.configured_size = None;
            loop_state.counts.outdated += 1;
            return FrameOutcome::Outdated;
        }
        wgpu::CurrentSurfaceTexture::Lost => {
            // Same reconfigure-on-next-call treatment as Outdated:
            // without this, a later Lock at the same (width, height)
            // would skip surface.configure (since the cached size
            // still matches) and keep getting Lost forever instead of
            // ever recovering -- e.g. after a display or Space change,
            // or a fullscreen toggle. Missing here was a real bug, not
            // just an inconsistency with Outdated's own handling
            // (caught on review).
            loop_state.configured_size = None;
            loop_state.counts.other_failure += 1;
            return FrameOutcome::Lost;
        }
        wgpu::CurrentSurfaceTexture::Validation => {
            loop_state.counts.other_failure += 1;
            return FrameOutcome::Validation;
        }
    };
    // XOpenGL renders every frame into its FBO and only blits it to the
    // window in Unlock (XOpenGL.cpp:2771-2825); the surface texture is
    // the post-process output, not the draw target.
    let output_view = texture
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let output_width = texture.texture.width();
    let output_height = texture.texture.height();
    let (scene_width, scene_height) = loop_state.logical_scene_size.unwrap_or((output_width, output_height));
    loop_state.present_viewport = loop_state.logical_scene_size.map(|_| {
        aspect_fit(output_width, output_height, scene_width, scene_height)
    });
    let scene = loop_state.ensure_scene_target(
        &created.device,
        scene_width,
        scene_height,
        texture.texture.format(),
    );
    begin_offscreen_frame(created, loop_state, &scene, clear_color);
    if let Some(frame) = loop_state.in_progress.as_mut() {
        frame.presentable = FramePresentable::Surface(texture);
        frame.output = Some(output_view);
        frame.suboptimal = is_suboptimal;
    }
    // Not counted as `presented` here: a successful lock_frame only
    // means a frame was *acquired*, not that it will actually reach
    // the screen -- unlock_frame(present: false) (Blit=0, e.g. a
    // hit-testing pass) never presents it at all. The real `presented`
    // tally belongs in unlock_frame, counting only calls that actually
    // present (caught on review: counting here would have
    // over-counted relative to what Build/run_wgpu_smoke.py's
    // presented>0 check is meant to mean).
    FrameOutcome::Presented
}
/// Engine-owner adapter that keeps WGPU SDK types behind this crate's feature boundary.
pub fn lock_frame_rgba(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    clear_color: [f32; 4],
    vsync: u8,
) -> FrameOutcome {
    let present_mode = match vsync {
        0 => wgpu::PresentMode::Immediate,
        2 => wgpu::PresentMode::FifoRelaxed,
        _ => wgpu::PresentMode::Fifo,
    };
    lock_frame(
        created,
        loop_state,
        width,
        height,
        wgpu::Color {
            r: f64::from(clear_color[0]),
            g: f64::from(clear_color[1]),
            b: f64::from(clear_color[2]),
            a: f64::from(clear_color[3]),
        },
        present_mode,
    )
}

/// Begin a capture/readback frame on a headless device, without creating or
/// pretending to present a window surface.
pub fn lock_capture_only_frame_rgba(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    clear_color: [f32; 4],
) -> FrameOutcome {
    loop_state.ensure_capture_initialized();
    // Share the non-presented-frame counter with occluded surface frames.
    loop_state.counts.occluded += 1;
    let format = if loop_state.srgb_framebuffer {
        wgpu::TextureFormat::Bgra8UnormSrgb
    } else {
        wgpu::TextureFormat::Bgra8Unorm
    };
    begin_capture_only_frame(created, loop_state, width, height, format, wgpu::Color {
        r: f64::from(clear_color[0]),
        g: f64::from(clear_color[1]),
        b: f64::from(clear_color[2]),
        a: f64::from(clear_color[3]),
    });
    FrameOutcome::CaptureOnly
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
    if supported.contains(&requested) {
        requested
    } else {
        wgpu::PresentMode::Fifo
    }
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
pub fn hdr_surface(caps: &wgpu::SurfaceCapabilities, requested: bool, srgb: bool) -> Option<(wgpu::TextureFormat, wgpu::SurfaceColorSpace)> {
    if !requested { return None; }
    let format = wgpu::TextureFormat::Rgba16Float;
    let (space, flag) = if srgb {
        (wgpu::SurfaceColorSpace::ExtendedSrgbLinear, wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR)
    } else {
        (wgpu::SurfaceColorSpace::ExtendedSrgb, wgpu::SurfaceColorSpaces::EXTENDED_SRGB)
    };
    caps.color_spaces(format).contains(flag).then_some((format, space))
}

pub fn surface_color_format(
    formats: &[wgpu::TextureFormat],
    srgb: bool,
) -> Option<wgpu::TextureFormat> {
    let preferred = *formats.first()?;
    let wanted = if srgb {
        preferred.add_srgb_suffix()
    } else {
        preferred.remove_srgb_suffix()
    };
    Some(if formats.contains(&wanted) {
        wanted
    } else {
        preferred
    })
}

/// Real `lock_frame`/`unlock_frame` encoder-and-draw-queue machinery,
/// exercised against a caller-owned offscreen `&wgpu::Texture`
/// instead of acquiring one from a real surface -- the real
/// production entry point for every actual `WgpuDrv.cpp` call site is
/// still `lock_frame` alone; this exists only so this crate's own
/// tests can drive the *real* `RenderLoop` code (not a hand-written
/// replica of its reasoning) while no real OS window is available
/// (this session's own established constraint: a Rust `#[test]`
/// cannot create one on macOS). Always succeeds (no `Occluded`/
/// `Timeout`/etc. to report -- those are real `Surface::
/// get_current_texture` outcomes an offscreen `wgpu::Texture` has no
/// equivalent of) and always marks the frame non-suboptimal (no
/// surface to reconfigure). Panics (`debug_assert!`-free, a real
/// `assert!`, since a caller passing a non-`RENDER_ATTACHMENT`
/// texture is a real programming error, not a runtime condition) if
/// `target` was not created with `TextureUsages::RENDER_ATTACHMENT`.
pub fn begin_offscreen_frame(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    target: &wgpu::Texture,
    clear_color: wgpu::Color,
) {
    assert!(
        target
            .usage()
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT),
        "begin_offscreen_frame's target must be created with TextureUsages::RENDER_ATTACHMENT"
    );
    loop_state.discard_in_progress_frame();
    cold_trace::begin_frame();
    // Same real per-frame reset lock_frame itself does -- see its own
    // comment at the equivalent point for the full reasoning.
    loop_state.world_scale_state.begin_frame();
    loop_state.frame_uniforms_segments.clear();
    loop_state.batches.clear();
    // XOpenGL reuses the last SetSceneNode projection for 2D draws in frames
    // that never call it (modelviewprojMat, XOpenGL.cpp:1832/1879). Seed the
    // frame's segment from last_scene so those draws are not dropped.
    if let Some(scene) = loop_state.last_scene {
        loop_state.set_scene_node(&created.device, &created.queue, &scene);
    }
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = created
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("hp2-wgpu offscreen frame encoder"),
        });
    if loop_state.gpu_timing.is_none() && created.device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
        loop_state.gpu_timing = Some(gpu_timing::GpuTiming::new(&created.device, &created.queue));
    }
    let gpu_sample = loop_state.gpu_timing.as_mut().and_then(|timing| timing.begin(&created.device));
    let depth_view = loop_state
        .ensure_depth_target(&created.device, target.width(), target.height())
        .clone();
    {
        let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("hp2-wgpu offscreen clear pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(depth_clear_attachment(&depth_view)),
            timestamp_writes: loop_state.gpu_timing.as_ref().zip(gpu_sample.as_ref()).map(|(timing, sample)| timing.start_writes(sample)),
            ..Default::default()
        });
    }
    if let Some(trace) = loop_state.texture_trace.as_mut() {
        trace.frame += 1;
        trace.updates = 0;
    }
    loop_state.in_progress = Some(InProgressFrame {
        size: (target.width(), target.height()),
        color_drawn: false,
        presentable: FramePresentable::Offscreen,
        view,
        output: None,
        encoder,
        gpu_sample,
        color_format: target.format(),
        color_sampleable: target.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING),
        samples: 1,
        suboptimal: false,
    });
}

/// Depth attachment that clears to 1.0 (`glClearDepth(1.0)` +
/// `glClear(GL_DEPTH_BUFFER_BIT)`, XOpenGL.cpp:2528-2546/3039).
fn depth_clear_attachment(view: &wgpu::TextureView) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(1.0),
            store: wgpu::StoreOp::Store,
        }),
        stencil_ops: None,
    }
}

/// `FramePresentable::CaptureOnly`'s frame start: (re)uses
/// `loop_state.capture_target` at `width`x`height`/`format`, then
/// begins the frame into it exactly like `begin_offscreen_frame`.
fn begin_capture_only_frame(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    clear_color: wgpu::Color,
) {
    let target = match loop_state.capture_target.take() {
        Some(texture)
            if texture.width() == width
                && texture.height() == height
                && texture.format() == format =>
        {
            texture
        }
        _ => created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hp2-wgpu occluded capture target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        }),
    };
    let (scene_width, scene_height) = loop_state.logical_scene_size.unwrap_or((width, height));
    loop_state.present_viewport = loop_state.logical_scene_size.map(|_| {
        aspect_fit(width, height, scene_width, scene_height)
    });
    let scene = loop_state.ensure_scene_target(&created.device, scene_width, scene_height, format);
    begin_offscreen_frame(created, loop_state, &scene, clear_color);
    if let Some(frame) = loop_state.in_progress.as_mut() {
        frame.presentable = FramePresentable::CaptureOnly(target.clone());
        frame.output = Some(target.create_view(&wgpu::TextureViewDescriptor::default()));
    }
    loop_state.capture_target = Some(target);
}

/// Dispatches `batches` into `frame.encoder`, lazily building
/// whatever pipelines/sampler/`dummy_texture` they need, in real push
/// order (`Batch`'s own doc has the full real citation for why real
/// call order, not a per-primitive-kind fixed order, is required).
/// Does not submit `frame.encoder` or touch `loop_state.in_progress`
/// at all -- shared by two real callers with two different real
/// submit/frame-lifetime needs of their own: `unlock_frame` (frame-
/// end, submits once itself afterward) and `RenderLoop::
/// flush_pending_batches` (mid-frame, submits and replaces `frame.
/// encoder` with a fresh one itself afterward, keeping the frame
/// open for more draws). A `Tiles`/`Triangles`/`Complex` batch
/// referencing a `cache_id` that was never (or not yet) uploaded into
/// `loop_state.texture_cache` is skipped cleanly (not a panic) -- a
/// real, reachable transient condition, matching `queue_tile`'s own
/// doc. Each chunk's own real `DrawID`s are re-indexed to start at
/// `0`, chunked at `draw::MAX_DRAWS` (matching the real GLSL
/// batcher's own `Flush(true)`-when-full behavior, `DrawSimple.cpp:
/// 68-69`/`DrawTile.cpp:188-197`, no line or tile is ever lost).
fn dispatch_batches(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    frame: &mut InProgressFrame,
    batches: Vec<Batch>,
    retain_reads: bool,
) {
    // Only retain readers if this encoder will remain open after dispatch.
    if retain_reads {
        for batch in &batches {
            for (id, role) in batch.payload.texture_reads() {
                if let Some(id) = id {
                    *loop_state.encoded_texture_reads.entry(id).or_insert(0) |= role;
                }
            }
        }
    }
    frame.color_drawn |= batches.iter().any(|batch| batch.state.color_write);
    // Every (kind, format, RenderState) a batch uses needs its own
    // pipeline (RenderLoop::line_pipelines' own doc).
    let format = frame.color_format;
    let device = &created.device;
    // All draws of this flush replay in one render pass (`draw::DrawArena`).
    let mut arena = draw::DrawArena::default();
    let pipeline_started = cold_trace::start();
    let pipeline_count = |state: &RenderLoop| state.line_pipelines.len() + state.tile_pipelines.len()
        + state.point_pipelines.len() + state.gouraud_pipelines.len() + state.complex_pipelines.len();
    let before = pipeline_started.map(|_| pipeline_count(loop_state)).unwrap_or(0);
    for batch in &batches {
        let key = (format, batch.state, frame.samples);
        match &batch.payload {
            BatchPayload::Lines(_) => {
                loop_state
                    .line_pipelines
                    .entry(key)
                    .or_insert_with(|| draw::SimpleLinePipeline::new_with_samples(device, format, batch.state, frame.samples));
            }
            BatchPayload::Tiles { .. } => {
                loop_state
                    .tile_pipelines
                    .entry(key)
                    .or_insert_with(|| draw::TilePipeline::new_with_samples(device, format, batch.state, frame.samples));
            }
            BatchPayload::Points(_) => {
                loop_state.point_pipelines.entry(key).or_insert_with(|| {
                    draw::SimpleTrianglePipeline::new_with_samples(device, format, batch.state, frame.samples)
                });
            }
            BatchPayload::Triangles { .. } => {
                loop_state
                    .gouraud_pipelines
                    .entry(key)
                    .or_insert_with(|| draw::GouraudPipeline::new_with_samples(device, format, batch.state, frame.samples));
            }
            BatchPayload::Complex { .. } => {
                loop_state
                    .complex_pipelines
                    .entry(key)
                    .or_insert_with(|| draw::ComplexPipeline::new_with_samples(device, format, batch.state, frame.samples));
            }
        }
    }
    if pipeline_started.is_some() {
        cold_trace::pipelines(pipeline_started, pipeline_count(loop_state) - before);
    }
    // Every resident texture a batch will bind needs its own key's
    // sampler (RenderLoop::samplers' own doc).
    for batch in &batches {
        match &batch.payload {
            BatchPayload::Tiles { cache_id, .. } | BatchPayload::Triangles { cache_id, .. } => {
                loop_state.ensure_sampler(&created.device, *cache_id);
            }
            BatchPayload::Complex {
                diffuse_cache_id,
                light_map_cache_id,
                fog_map_cache_id,
                ..
            } => {
                loop_state.ensure_sampler(&created.device, *diffuse_cache_id);
                for id in [light_map_cache_id, fog_map_cache_id].into_iter().flatten() {
                    loop_state.ensure_sampler(&created.device, *id);
                }
            }
            BatchPayload::Lines(_) | BatchPayload::Points(_) => {}
        }
    }
    // Real 1x1 opaque white dummy texture (RenderLoop::dummy_texture's
    // own doc has the full real reasoning) -- only actually needed
    // when some real Complex batch is missing a real light-map or
    // fog-map binding (light_map_cache_id/fog_map_cache_id is None
    // for whichever of the two is absent -- a batch can have either,
    // both, or neither None).
    if loop_state.dummy_texture.is_none()
        && batches.iter().any(|b| {
            matches!(
                &b.payload,
                BatchPayload::Complex {
                    light_map_cache_id: None,
                    ..
                } | BatchPayload::Complex {
                    fog_map_cache_id: None,
                    ..
                }
            )
        })
    {
        loop_state.dummy_texture = Some(texture::create_gpu_texture(
            created,
            1,
            1,
            &[255, 255, 255, 255],
            false,
        ));
    }

    // lock_frame/begin_offscreen_frame always create it before any
    // frame can be in progress.
    let depth_target = &loop_state
        .depth_target
        .as_ref()
        .expect("the frame-begin functions create the depth target")
        .1;
    for batch in &batches {
        let key = (format, batch.state, frame.samples);
        let buffer = &loop_state.frame_uniforms_segments[batch.segment];
        match &batch.payload {
            BatchPayload::Lines(lines) => {
                let pipeline = &loop_state.line_pipelines[&key];
                let mut vertices = Vec::new();
                let mut draw_params: Vec<draw::DrawParams> = Vec::new();
                for line in lines {
                    // Real GLSL batcher's own Flush(true)-when-full
                    // behavior (DrawSimple.cpp:68-69) -- chunk, never
                    // drop; queue_line's own doc has the full
                    // reasoning.
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_line(pipeline, buffer, &vertices, &draw_params);
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    vertices.push(draw::LineVertex {
                        coords: line.p1,
                        draw_id,
                    });
                    vertices.push(draw::LineVertex {
                        coords: line.p2,
                        draw_id,
                    });
                    draw_params.push(draw::DrawParams {
                        draw_color: line.color,
                    });
                }
                if !draw_params.is_empty() {
                    arena.push_line(pipeline, buffer, &vertices, &draw_params);
                }
            }
            BatchPayload::Tiles { cache_id, entries } => {
                // A cache_id never (or not yet) uploaded is a real,
                // reachable transient condition -- queue_tile's own
                // doc has the full reasoning -- dropped cleanly, not
                // a panic.
                let Some(cached) = loop_state.texture_cache.get(*cache_id) else {
                    continue;
                };
                let pipeline = &loop_state.tile_pipelines[&key];
                let sampler = loop_state.sampler_for(cached);
                let mut vertices: Vec<draw::TileVertex> = Vec::new();
                let mut draw_params: Vec<draw::TileDrawParams> = Vec::new();
                for tile in entries {
                    // Same real chunk-not-drop reasoning as the
                    // Lines arm above, this time matching DrawTile.
                    // cpp:188-197's own CanBuffer/Flush check.
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_tile(pipeline, buffer, &vertices, &draw_params, &cached.view, sampler);
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    let draw::TileQuadCorners {
                        top_left,
                        top_right,
                        bottom_right,
                        bottom_left,
                    } = tile.corners;
                    // Real DrawTile.cpp:219-241's own two-triangle,
                    // shared-diagonal layout: top_left/bottom_right
                    // each appear in both triangles.
                    vertices.push(draw::TileVertex {
                        coords: top_left.0,
                        draw_id,
                        tex_coords: top_left.1,
                    });
                    vertices.push(draw::TileVertex {
                        coords: top_right.0,
                        draw_id,
                        tex_coords: top_right.1,
                    });
                    vertices.push(draw::TileVertex {
                        coords: bottom_right.0,
                        draw_id,
                        tex_coords: bottom_right.1,
                    });
                    vertices.push(draw::TileVertex {
                        coords: top_left.0,
                        draw_id,
                        tex_coords: top_left.1,
                    });
                    vertices.push(draw::TileVertex {
                        coords: bottom_right.0,
                        draw_id,
                        tex_coords: bottom_right.1,
                    });
                    vertices.push(draw::TileVertex {
                        coords: bottom_left.0,
                        draw_id,
                        tex_coords: bottom_left.1,
                    });
                    draw_params.push(draw::TileDrawParams {
                        draw_color: tile.draw_color,
                        draw_flags: tile.draw_flags,
                        _padding: [0; 3],
                    });
                }
                if !draw_params.is_empty() {
                    arena.push_tile(pipeline, buffer, &vertices, &draw_params, &cached.view, sampler);
                }
            }
            BatchPayload::Points(points) => {
                let pipeline = &loop_state.point_pipelines[&key];
                let mut vertices: Vec<draw::LineVertex> = Vec::new();
                let mut draw_params: Vec<draw::DrawParams> = Vec::new();
                for point in points {
                    // Same real chunk-not-drop reasoning as the
                    // Lines/Tiles arms above.
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_point(pipeline, buffer, &vertices, &draw_params);
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    let draw::PointQuadCorners {
                        top_left,
                        top_right,
                        bottom_right,
                        bottom_left,
                    } = point.corners;
                    // Same real two-triangle, shared-diagonal layout
                    // as the Tiles arm's own TileQuadCorners (no
                    // tex_coords here -- LineVertex has none).
                    vertices.push(draw::LineVertex {
                        coords: top_left,
                        draw_id,
                    });
                    vertices.push(draw::LineVertex {
                        coords: top_right,
                        draw_id,
                    });
                    vertices.push(draw::LineVertex {
                        coords: bottom_right,
                        draw_id,
                    });
                    vertices.push(draw::LineVertex {
                        coords: top_left,
                        draw_id,
                    });
                    vertices.push(draw::LineVertex {
                        coords: bottom_right,
                        draw_id,
                    });
                    vertices.push(draw::LineVertex {
                        coords: bottom_left,
                        draw_id,
                    });
                    draw_params.push(draw::DrawParams {
                        draw_color: point.color,
                    });
                }
                if !draw_params.is_empty() {
                    arena.push_point(pipeline, buffer, &vertices, &draw_params);
                }
            }
            BatchPayload::Triangles { cache_id, meshes } => {
                // Same real reachable-transient-condition reasoning
                // as the Tiles arm above.
                let Some(cached) = loop_state.texture_cache.get(*cache_id) else {
                    continue;
                };
                let pipeline = &loop_state.gouraud_pipelines[&key];
                let sampler = loop_state.sampler_for(cached);
                let mut vertices: Vec<draw::GouraudVertex> = Vec::new();
                let mut draw_params: Vec<draw::GouraudDrawParams> = Vec::new();
                for mesh in meshes {
                    // Same real chunk-not-drop reasoning as the
                    // Lines/Tiles/Points arms above -- one real mesh
                    // is one draw_id/one draw_params entry here (like
                    // one tile is one draw_id), regardless of how
                    // many actual GPU vertices that one mesh itself
                    // contributes (variable, unlike Tile's fixed 6).
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_gouraud(pipeline, buffer, &vertices, &draw_params, &cached.view, sampler);
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    vertices.extend(mesh.vertices.iter().map(|v| draw::GouraudVertex {
                        coords: v.coords,
                        draw_id,
                        tex_coords: v.tex_coords,
                        light_color: v.light_color,
                        fog_color: v.fog_color,
                    }));
                    draw_params.push(draw::GouraudDrawParams {
                        diffuse_info: mesh.diffuse_info,
                        draw_color: mesh.draw_color,
                        draw_flags: mesh.draw_flags,
                        _padding: [0; 3],
                    });
                }
                if !draw_params.is_empty() {
                    arena.push_gouraud(pipeline, buffer, &vertices, &draw_params, &cached.view, sampler);
                }
            }
            BatchPayload::Complex {
                diffuse_cache_id,
                light_map_cache_id,
                fog_map_cache_id,
                surfaces,
            } => {
                // Same real reachable-transient-condition reasoning
                // as the Tiles/Triangles arms above -- the real
                // diffuse texture specifically, not degradable the
                // way light-map/fog-map are (queue_complex_surface's
                // own doc has the full real reasoning for both).
                let Some(diffuse_cached) = loop_state.texture_cache.get(*diffuse_cache_id) else {
                    continue;
                };
                let pipeline = &loop_state.complex_pipelines[&key];
                let sampler = loop_state.sampler_for(diffuse_cached);
                // A real light-map/fog-map cache_id here is always
                // already resident (queue_complex_surface only ever
                // records Some(cache_id) after a successful real
                // texture_cache.get) -- the dummy texture (RenderLoop::
                // dummy_texture's own doc) covers the real None case,
                // just ensured above whenever any batch needs it. It only
                // fills the bind group layout (its DF_LightMap/DF_FogMap
                // flag is off), so the diffuse sampler serves it.
                let layer = |cache_id: &Option<u64>| match cache_id {
                    Some(id) => {
                        let cached = loop_state
                            .texture_cache
                            .get(*id)
                            .expect("queue_complex_surface only records an already-cached id");
                        (&cached.view, loop_state.sampler_for(cached))
                    }
                    None => (
                        &loop_state
                            .dummy_texture
                            .as_ref()
                            .expect("dummy_texture was just ensured above")
                            .view,
                        sampler,
                    ),
                };
                let (light_map_view, light_map_sampler) = layer(light_map_cache_id);
                let (fog_map_view, fog_map_sampler) = layer(fog_map_cache_id);
                let mut vertices: Vec<draw::ComplexVertex> = Vec::new();
                let mut draw_params: Vec<draw::ComplexDrawParams> = Vec::new();
                for surface in surfaces {
                    // Same real chunk-not-drop reasoning as the
                    // Tiles/Triangles arms above -- one real surface
                    // is one draw_id/one draw_params entry, regardless
                    // of its own variable vertex count.
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_complex(pipeline, buffer, &vertices, &draw_params, [(&diffuse_cached.view, sampler), (light_map_view, light_map_sampler), (fog_map_view, fog_map_sampler)]);
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    vertices.extend(surface.vertices.iter().map(|v| draw::ComplexVertex {
                        coords: v.coords,
                        draw_id,
                    }));
                    draw_params.push(draw::ComplexDrawParams {
                        diffuse_uv: surface.diffuse_uv,
                        light_map_uv: surface.light_map_uv,
                        fog_map_uv: surface.fog_map_uv,
                        diffuse_info: surface.diffuse_info,
                        x_axis: surface.x_axis,
                        y_axis: surface.y_axis,
                        draw_flags: surface.draw_flags,
                        _padding: [0; 3],
                    });
                }
                if !draw_params.is_empty() {
                    arena.push_complex(pipeline, buffer, &vertices, &draw_params, [(&diffuse_cached.view, sampler), (light_map_view, light_map_sampler), (fog_map_view, fog_map_sampler)]);
                }
            }
        }
    }
    arena.submit(&created.device, &created.queue, &mut frame.encoder, &frame.view, depth_target);
}

/// Replaces the per-frame-end half of `UWgpuRenderDevice::Unlock`.
/// `present`, matching the real `Unlock(UBOOL Blit)`'s own parameter
/// (`ThirdParty/XOpenGLDrv/Src/XOpenGL.cpp`'s own `Unlock` only blits
/// when `Blit` is set -- used for render passes that should not
/// actually reach the screen, e.g. hit-testing passes): `true` submits
/// and presents the frame `lock_frame` began; `false` submits without
/// presenting and invalidates the surface configuration. Vulkan does not
/// release discarded swapchain images, so the next lock must recreate the
/// swapchain. Never calls
/// `queue.present` at all for a `FramePresentable::Offscreen` frame
/// (`begin_offscreen_frame`'s own doc), regardless of `present` --
/// there is no real surface to present to.
///
/// Before submitting, flushes `loop_state.batches` (`RenderLoop::
/// queue_line`/`queue_tile`) into the frame's own `CommandEncoder`,
/// *after* the clear pass already recorded into it, in real push
/// order (`Batch`'s own doc has the full real citation for why real
/// call order, not a per-primitive-kind fixed order, is required):
/// one combined `Load`-mode `record()` call per batch (or per
/// `draw::MAX_DRAWS`-sized chunk of a batch, for any batch larger
/// than that -- matching the real GLSL batcher's own `Flush(true)`-
/// when-full behavior, `DrawSimple.cpp:68-69`/`DrawTile.cpp:188-197`,
/// no line or tile is ever lost), each bound to its own batch's real
/// segment (`RenderLoop::frame_uniforms_segments`'s own doc has the
/// full real bug this fixes) rather than one pass for the whole frame
/// sharing a single `FrameUniforms` buffer, and not one GPU operation
/// per engine draw call either (matching this crate's own real GLSL-
/// batching precedent: one real GPU draw call batches many logical
/// ones via `DrawID`). Each chunk's own real `DrawID`s are re-indexed
/// to start at `0`. A `Tiles` batch referencing a `cache_id` that was
/// never (or not yet) uploaded into `loop_state.texture_cache` is
/// skipped cleanly (not a panic) -- a real, reachable transient
/// condition, matching `queue_tile`'s own doc. Skipped entirely
/// (queue cleared either way) if nothing was queued.
///
/// `loop_state.counts.presented` is incremented here, not in
/// `lock_frame`, and only when `present` is `true` -- a successful
/// `lock_frame` only acquired a frame; `unlock_frame(present: false)`
/// never actually presents it, and counting it as `presented` would
/// have over-counted relative to what callers like
/// `Build/run_wgpu_smoke.py`'s `presented > 0` check mean by the name
/// (caught on review, not self-caught). A `Suboptimal` frame
/// (`lock_frame`'s own `InProgressFrame::suboptimal`) clears
/// `loop_state.configured_size` regardless of `present` -- it is a
/// property of the surface itself (`Surface::get_current_texture`'s
/// own doc: "usable now, but reconfigure soon"), not of what this one
/// call chose to do with the frame it got, so the next `lock_frame`
/// reconfigures either way.
///
/// Returns `false` if no render frame was acquired (for example, an occluded
/// surface). Pending queue writes still need a submission: uploads and scene
/// uniforms are produced even on skipped frames, and otherwise their staging
/// resources accumulate until a later successful render submission.
pub fn unlock_frame(created: &CreatedDevice, loop_state: &mut RenderLoop, present: bool) -> bool {
    let Some(mut frame) = loop_state.in_progress.take() else {
        created.queue.submit([]);
        return false;
    };
    loop_state.world_scale_state.finish_frame();
    // Owned locally (not borrowed from loop_state) specifically so
    // the loop below can freely take immutable borrows of loop_
    // state's other fields (frame_uniforms_segments, texture_cache,
    // line_pipeline, tile_pipeline, sampler) without fighting the
    // borrow checker over two different fields of the same struct --
    // already empty in loop_state.batches after this, equivalent to
    // the explicit clear() a lone-queue design would still need.
    let batches = std::mem::take(&mut loop_state.batches);
    dispatch_batches(created, loop_state, &mut frame, batches, false);
    // Blit only, like XOpenGL's `if (Blit)` around PostProcess_Prog
    // (XOpenGL.cpp:2802-2825): a Blit=0 frame never reaches the output.
    let timed = present && frame.output.is_some();
    if present && let Some(output) = frame.output.take() {
        loop_state.record_post_process(created, &mut frame, &output);
    }
    if timed && let (Some(timing), Some(sample)) = (loop_state.gpu_timing.as_ref(), frame.gpu_sample.as_ref()) {
        timing.finish(&mut frame.encoder, sample);
    }
    let pacing = native_pacing_enabled();
    let submit_start = if pacing { native_pacing_now_ns() } else { 0 };
    created.queue.submit(std::iter::once(frame.encoder.finish()));
    loop_state.encoded_texture_reads.clear();
    if pacing {
        let end = native_pacing_now_ns();
        NATIVE_PACING_RECORDS.with(|records| records.borrow_mut().push(NativePacingRecord::Submit { start: submit_start, end }));
    }
    if timed && let (Some(timing), Some(sample)) = (loop_state.gpu_timing.as_mut(), frame.gpu_sample.as_ref()) {
        timing.submitted(sample);
    }
    match frame.presentable {
        FramePresentable::Surface(texture) if present => {
            // XOpenGL.cpp:2829-2831: capture runs after the frame is fully
            // rendered and immediately before the swap -- here, after the
            // submit above and before present.
            capture_presented_frame(created, loop_state, &texture.texture);
            let start = if pacing { native_pacing_now_ns() } else { 0 };
            created.queue.present(texture);
            if pacing {
                let end = native_pacing_now_ns();
                NATIVE_PACING_RECORDS.with(|records| records.borrow_mut().push(NativePacingRecord::Present { start, end }));
            }
            loop_state.counts.presented += 1;
        }
        FramePresentable::Surface(_) => {
            // Emscripten EGL discards the acquired texture without consuming a
            // swapchain slot. Reconfiguring here would wait on browser GPU work.
            if !cfg!(target_os = "emscripten") || created.backend != wgpu::Backend::Gl {
                loop_state.configured_size = None;
            }
        }
        // Same Blit-only capture point, minus the present (`CaptureOnly`'s
        // own doc); not counted as presented.
        FramePresentable::CaptureOnly(texture) if present => {
            capture_presented_frame(created, loop_state, &texture);
        }
        _ => {}
    }
    if frame.suboptimal {
        loop_state.configured_size = None;
    }
    true
}

/// Real `HPCapturePresentedFrame` (XOpenGL.cpp:2707-2767) for a wgpu
/// surface texture: no-op unless `HP2_CAPTURE_FRAMES` is on. Reads the
/// finished frame back (`capture::read_texture_rgba8`, top row first --
/// wgpu needs no bottom-up flip, unlike `glReadPixels`) and appends it via
/// `capture::FrameCapture::write_frame`, recording the real adapter name
/// as `renderer` (XOpenGL's `GL_RENDERER` equivalent). A swapchain that
/// could not get `COPY_SRC` (`lock_frame`'s own capability check), or an
/// unsupported surface format, disables capture with one warning instead
/// of failing every frame -- same as XOpenGL's own write-failure path.
fn capture_presented_frame(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    texture: &wgpu::Texture,
) {
    let Some(frame_capture) = loop_state.capture.as_mut() else {
        return;
    };
    if !frame_capture.is_enabled() || !frame_capture.wants_presented_frame() {
        return;
    }
    if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
        log::warn!("WgpuDrv: surface does not support COPY_SRC; disabling frame capture");
        loop_state.capture = None;
        return;
    }
    let Some(rgba) = capture::read_texture_rgba8(created, texture) else {
        log::warn!(
            "WgpuDrv: surface format {:?} unsupported for frame capture; disabling it",
            texture.format()
        );
        loop_state.capture = None;
        return;
    };
    if let Err(error) = frame_capture.write_frame(
        &rgba,
        texture.width(),
        texture.height(),
        loop_state.backing_scale,
        &created.adapter_name,
    ) {
        log::warn!("WgpuDrv: frame capture write failed ({error}); disabling capture");
    }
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
        let raw_window_handle = raw_window_handle::RawWindowHandle::AppKit(
            raw_window_handle::AppKitWindowHandle::new(ns_view),
        );
        let raw_display_handle = raw_window_handle::RawDisplayHandle::AppKit(
            raw_window_handle::AppKitDisplayHandle::new(),
        );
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
mod tests {
    #[test]
    fn discarded_frame_clears_readers_but_retains_capacity() {
        let mut state = super::RenderLoop::new();
        state.encoded_texture_reads.insert(42, 2);
        let capacity = state.encoded_texture_reads.capacity();
        state.discard_in_progress_frame();
        assert!(state.encoded_texture_reads.is_empty());
        assert_eq!(state.encoded_texture_reads.capacity(), capacity);
    }

    #[test]
    fn texture_input_fingerprint_covers_all_parts() {
        assert_eq!(super::texture_input_fingerprint([b"hello".as_slice()]), 0xa430d84680aabd0b);
        assert_eq!(
            super::texture_input_fingerprint([b"he".as_slice(), b"llo".as_slice()]),
            super::texture_input_fingerprint([b"hello".as_slice()])
        );
        assert_ne!(super::texture_input_fingerprint([b"hello".as_slice()]), super::texture_input_fingerprint([b"hellp".as_slice()]));
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn fullscreen_target_preflight_applies_rejects_and_restores_on_real_gpu() {
        let created = super::create_device_sync(super::BackendChoice::Auto, None::<super::HeadlessSurfaceCreator>).expect("GPU adapter");
        let mut state = super::RenderLoop::new();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let dimensions = |s: &super::RenderLoop| {
            let color = &s.scene_target.as_ref().unwrap().0;
            let depth = &s.depth_target.as_ref().unwrap().0;
            (color.width(), color.height(), depth.width(), depth.height())
        };
        let initial = state.prepare_logical_targets(&created.device, format, 640, 480).unwrap();
        assert!(state.scene_target.is_none());
        state.commit_logical_targets(initial);
        assert_eq!(dimensions(&state), (640, 480, 640, 480));
        let canceled = state.prepare_logical_targets(&created.device, format, 800, 600).unwrap();
        assert_eq!(dimensions(&state), (640, 480, 640, 480));
        drop(canceled);
        assert_eq!(dimensions(&state), (640, 480, 640, 480));
        let next = state.prepare_logical_targets(&created.device, format, 800, 600).unwrap();
        state.commit_logical_targets(next);
        assert_eq!(dimensions(&state), (800, 600, 800, 600));
        let too_large = created.device.limits().max_texture_dimension_2d + 1;
        assert!(state.prepare_logical_targets(&created.device, format, too_large, 1).is_err());
        assert_eq!(dimensions(&state), (800, 600, 800, 600));
        // BC1 cannot be a render attachment. This reaches WGPU validation,
        // rather than only exercising the size guard above.
        assert!(state.prepare_logical_targets(&created.device, wgpu::TextureFormat::Bc1RgbaUnorm, 8, 8).is_err());
        assert_eq!(dimensions(&state), (800, 600, 800, 600));
        let revert = state.prepare_logical_targets(&created.device, format, 640, 480).unwrap();
        assert_eq!(dimensions(&state), (800, 600, 800, 600));
        state.commit_logical_targets(revert);
        assert_eq!(dimensions(&state), (640, 480, 640, 480));
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn fullscreen_postprocess_letterbox_and_windowed_transition_on_gpu() {
        let created = super::create_device_sync(super::BackendChoice::Auto, None::<super::HeadlessSurfaceCreator>).unwrap();
        let device = &created.device;
        let queue = &created.queue;
        let texture = |width, height, usage| device.create_texture(&wgpu::TextureDescriptor {
            label: None, size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm, usage, view_formats: &[],
        });
        let source = texture(4, 4, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
        let output = texture(8, 4, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
        let source_view = source.create_view(&Default::default());
        let output_view = output.create_view(&Default::default());
        let mut uniforms: super::FrameUniforms = bytemuck::Zeroable::zeroed();
        uniforms.gamma = 1.0;
        uniforms.y_scale = 1.0;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: std::mem::size_of_val(&uniforms) as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&uniforms));
        let pipeline = super::draw::PostProcessPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);
        let readback = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 1024, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        for fullscreen in [true, false, true] {
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &source_view, depth_slice: None, resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::RED), store: wgpu::StoreOp::Store } })],
                    ..Default::default()
                });
            }
            pipeline.record_with_viewport(device, &mut encoder, &buffer, &source_view, &output_view,
                fullscreen.then(|| super::aspect_fit(8, 4, 4, 4)), None);
            encoder.copy_texture_to_buffer(wgpu::TexelCopyTextureInfo { texture: &output, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo { buffer: &readback, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(4) } },
                wgpu::Extent3d { width: 8, height: 4, depth_or_array_layers: 1 });
            queue.submit(Some(encoder.finish()));
            let slice = readback.slice(..);
            slice.map_async(wgpu::MapMode::Read, |result| result.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let bytes = slice.get_mapped_range().unwrap();
            let row = &bytes[256..];
            assert_eq!(&row[0..4], if fullscreen { &[0, 0, 0, 255] } else { &[255, 0, 0, 255] });
            assert_eq!(&row[12..16], &[255, 0, 0, 255]);
            assert_eq!(&row[28..32], if fullscreen { &[0, 0, 0, 255] } else { &[255, 0, 0, 255] });
            drop(bytes);
            readback.unmap();
        }
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn capture_only_matches_surface_letterboxing_on_gpu() {
        let gpu = super::create_device_sync(super::BackendChoice::Auto, None::<super::HeadlessSurfaceCreator>).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut capture = super::RenderLoop::new();
        let mut surface = super::RenderLoop::new();
        let output = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("simulated acquired surface"),
            size: wgpu::Extent3d { width: 8, height: 4, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        for logical in [Some((4, 4)), None, Some((4, 4))] {
            capture.set_logical_scene_size(logical);
            surface.set_logical_scene_size(logical);
            super::begin_capture_only_frame(&gpu, &mut capture, 8, 4, format, wgpu::Color::RED);
            let (width, height) = logical.unwrap_or((8, 4));
            let scene = surface.ensure_scene_target(&gpu.device, width, height, format);
            surface.present_viewport = logical.map(|_| super::aspect_fit(8, 4, width, height));
            super::begin_offscreen_frame(&gpu, &mut surface, &scene, wgpu::Color::RED);
            surface.in_progress.as_mut().unwrap().output = Some(output.create_view(&Default::default()));
            assert!(super::unlock_frame(&gpu, &mut surface, true));
            assert!(super::unlock_frame(&gpu, &mut capture, true));
            let actual = super::capture::read_texture_rgba8(&gpu, capture.capture_target.as_ref().unwrap()).unwrap();
            let expected = super::capture::read_texture_rgba8(&gpu, &output).unwrap();
            assert_eq!(actual, expected);
            let pixel = |x: usize, y: usize| &actual[(y * 8 + x) * 4..(y * 8 + x + 1) * 4];
            assert_eq!(pixel(0, 1), if logical.is_some() { &[0, 0, 0, 255] } else { &[255, 0, 0, 255] });
            assert_eq!(pixel(3, 1), &[255, 0, 0, 255]);
            assert_eq!(pixel(7, 1), if logical.is_some() { &[0, 0, 0, 255] } else { &[255, 0, 0, 255] });
            assert_eq!((capture.scene_target.as_ref().unwrap().0.width(), capture.scene_target.as_ref().unwrap().0.height()), (width, height));
        }
    }

    #[test]
    fn fullscreen_aspect_fit_centers_logical_scene() {
        assert_eq!(super::aspect_fit(1920, 1080, 800, 600), (240.0, 0.0, 1440.0, 1080.0));
        assert_eq!(super::aspect_fit(800, 1200, 800, 600), (0.0, 300.0, 800.0, 600.0));
        assert_eq!(super::aspect_fit(1600, 1200, 800, 600), (0.0, 0.0, 1600.0, 1200.0));
    }
    use super::*;

    // Real reference scene, loosely matching a typical in-game FSceneNode:
    // identity Coords/Uncoords, a square viewport, a 90-degree FOV --
    // chosen for round, easy-to-verify numbers, not copied from any
    // particular real capture.
    fn reference_perspective_scene() -> SceneFrame {
        SceneFrame {
            coords_origin: [0.0, 0.0, 0.0],
            coords_x_axis: [1.0, 0.0, 0.0],
            coords_y_axis: [0.0, 1.0, 0.0],
            coords_z_axis: [0.0, 0.0, 1.0],
            uncoords_origin: [0.0, 0.0, 0.0],
            uncoords_x_axis: [1.0, 0.0, 0.0],
            uncoords_y_axis: [0.0, 1.0, 0.0],
            uncoords_z_axis: [0.0, 0.0, 1.0],
            fx: 100.0,
            fy: 100.0,
            effective_fov_angle: 90.0,
            viewport_fov_angle: 90.0,
            is_ortho: false,
            is_wireframe_zfar: false,
            far_plane_scale: 1.0,
            gamma: 1.0,
            light_color_intensity: 1.5,
            light_map_intensity: 4.0,
        }
    }

    #[test]
    fn draw_2d_line_screen_to_coords_matches_the_real_source_formula() {
        // reference_perspective_scene(): fx=fy=100 -> aspect=1.0,
        // effective_fov_angle=90 -> r_proj_z=tan(45 deg)=1.0 ->
        // rfx2=rfy2=2.0*1.0/100.0=0.02, fx2=fy2=50.0. P=(0, 50, 1):
        // x = 0.02*1*(0-50) = -1.0, y = 0.02*1*(50-50) = 0.0, z = 1.0
        // -- DrawSimple.cpp:80's own real formula, hand-computed
        // independently of draw_2d_line_screen_to_coords's own
        // implementation.
        let out = draw_2d_line_screen_to_coords(
            &reference_perspective_scene(),
            50.0,
            50.0,
            [0.0, 50.0, 1.0],
        );
        assert!(
            (out[0] - (-1.0)).abs() < 1e-5,
            "expected x ~= -1.0, got {}",
            out[0]
        );
        assert!(
            (out[1] - 0.0).abs() < 1e-5,
            "expected y ~= 0.0, got {}",
            out[1]
        );
        assert_eq!(out[2], 1.0, "expected z to pass through P.Z unchanged");
    }

    #[test]
    fn draw_2d_line_screen_to_coords_uses_viewport_fov_angle_only_on_the_ortho_path() {
        // SetOrthoProjection (XOpenGL.cpp:1821) reads Viewport->Actor
        // ->FovAngle (viewport_fov_angle); SetProjection (1868) reads
        // Frame->EffectiveFovAngle (effective_fov_angle) -- a real,
        // deliberate difference between the two paths (SceneFrame's
        // own doc already notes this), not interchangeable. Exact
        // expected values, not just `assert_ne!` (an earlier version
        // of this test used `assert_ne!`, which would still pass if
        // the two branches were swapped -- caught on review): with
        // fx=fy=100, viewport_fov_angle=60, effective_fov_angle=90,
        // P=(0,50,1), fx2=fy2=50 -- ortho: r_proj_z=tan(30deg),
        // rfx2=2*tan(30deg)/100, x=rfx2*(0-50)=-tan(30deg)=-0.57735;
        // perspective: r_proj_z=tan(45deg)=1.0, rfx2=0.02,
        // x=0.02*(-50)=-1.0. Hand-verified independently before
        // relying on it, not just read off the implementation.
        let mut scene = reference_perspective_scene();
        scene.viewport_fov_angle = 60.0;
        scene.effective_fov_angle = 90.0;
        scene.is_ortho = true;
        let ortho_out = draw_2d_line_screen_to_coords(&scene, 50.0, 50.0, [0.0, 50.0, 1.0]);
        scene.is_ortho = false;
        let perspective_out = draw_2d_line_screen_to_coords(&scene, 50.0, 50.0, [0.0, 50.0, 1.0]);
        assert!(
            (ortho_out[0] - (-0.57735)).abs() < 1e-4,
            "expected ortho x ~= -tan(30deg) ~= -0.57735, got {}",
            ortho_out[0]
        );
        assert!(
            (perspective_out[0] - (-1.0)).abs() < 1e-5,
            "expected perspective x ~= -1.0, got {}",
            perspective_out[0]
        );
    }

    #[test]
    fn draw_2d_line_screen_to_coords_uses_the_passed_fx2_fy2_not_scene_fx_fy_times_half() {
        // Every other test in this file passes fx2/fy2 ==
        // scene.fx*0.5/scene.fy*0.5 (the value they'd coincidentally
        // equal if the real Draw2DLine call's own Frame happens to be
        // the same one the last SetSceneNode call cached) -- none of
        // them would catch a regression back to the earlier, wrong
        // version of this function that derived fx2/fy2 internally
        // from scene.fx/fy instead of using its own parameters
        // (6de550c's real bug). This test deliberately picks fx2/fy2
        // that differ from scene.fx*0.5/scene.fy*0.5 so the two
        // interpretations produce different, distinguishable outputs.
        //
        // reference_perspective_scene(): fx=fy=100 (so scene.fx*0.5 =
        // scene.fy*0.5 = 50.0, deliberately NOT passed here),
        // effective_fov_angle=90 -> r_proj_z=tan(45deg)=1.0 ->
        // rfx2=rfy2=2.0*1.0/100.0=0.02. P=(0, 50, 1), fx2=30.0,
        // fy2=70.0 (both != 50.0): x = 0.02*1*(0-30) = -0.6,
        // y = 0.02*1*(50-70) = -0.4 -- hand-computed independently,
        // not read off the implementation. The old, wrong, scene-
        // derived behavior would instead ignore these and compute
        // x = -1.0, y = 0.0 (the same result the first test above
        // gets with fx2=fy2=50.0), a clearly different value.
        let out = draw_2d_line_screen_to_coords(
            &reference_perspective_scene(),
            30.0,
            70.0,
            [0.0, 50.0, 1.0],
        );
        assert!(
            (out[0] - (-0.6)).abs() < 1e-5,
            "expected x ~= -0.6 (from the passed fx2=30.0, not scene.fx*0.5=50.0), got {}",
            out[0]
        );
        assert!(
            (out[1] - (-0.4)).abs() < 1e-5,
            "expected y ~= -0.4 (from the passed fy2=70.0, not scene.fy*0.5=50.0), got {}",
            out[1]
        );
    }

    #[test]
    fn resolve_point_z_matches_the_real_draw_2d_point_z_adjustment() {
        // Real DrawSimple.cpp:170-173: ortho always forces Z=1.0
        // regardless of the input Z's own sign or magnitude; non-
        // ortho negates a negative Z, leaves a non-negative Z alone.
        assert_eq!(
            resolve_point_z(true, -7.0),
            1.0,
            "ortho must force Z=1.0 even when the input Z is negative"
        );
        assert_eq!(
            resolve_point_z(true, 7.0),
            1.0,
            "ortho must force Z=1.0 even when the input Z is already positive"
        );
        assert_eq!(
            resolve_point_z(false, -7.0),
            7.0,
            "non-ortho must negate a negative Z"
        );
        assert_eq!(
            resolve_point_z(false, 7.0),
            7.0,
            "non-ortho must leave a non-negative Z unchanged"
        );
    }

    #[test]
    fn frame_uniforms_view_and_model_mat_match_the_real_fixed_source_values() {
        let out = compute_frame_uniforms(&reference_perspective_scene());
        // XOpenGL.cpp's own Init: glm::scale(mat4(1), vec3(1,-1,-1)),
        // set once and never recomputed per frame -- not derived from
        // any SceneFrame field, so this must hold regardless of input.
        assert_eq!(
            out.view_mat,
            glam::Mat4::from_scale(glam::Vec3::new(1.0, -1.0, -1.0))
        );
        assert_eq!(out.model_mat, glam::Mat4::IDENTITY);
        // modelview_mat = view_mat * model_mat, modelviewproj_mat =
        // proj_mat * modelview_mat -- SetOrthoProjection/SetProjection's
        // own real composition order ("yes, this is right" in the
        // source's own comment), checked here by reconstructing it
        // independently from the three returned factors rather than
        // trusting the function got its own multiplication right.
        assert_eq!(out.modelview_mat, out.view_mat * out.model_mat);
        assert_eq!(out.modelviewproj_mat, out.proj_mat * out.modelview_mat);
    }

    #[test]
    fn frame_uniforms_frame_coords_use_the_real_column_order() {
        let mut scene = reference_perspective_scene();
        scene.coords_origin = [1.0, 2.0, 3.0];
        scene.coords_x_axis = [4.0, 5.0, 6.0];
        scene.coords_y_axis = [7.0, 8.0, 9.0];
        scene.coords_z_axis = [10.0, 11.0, 12.0];
        let out = compute_frame_uniforms(&scene);
        // UpdateCoords: FrameCoords[0..3] = Origin, XAxis, YAxis, ZAxis,
        // each a glm column (glam::Mat4::from_cols matches glm's own
        // column-major convention) with w=0, not w=1 -- these are
        // direction-like basis vectors, not a translated point, in the
        // real source.
        assert_eq!(out.frame_coords.col(0), glam::Vec4::new(1.0, 2.0, 3.0, 0.0));
        assert_eq!(out.frame_coords.col(1), glam::Vec4::new(4.0, 5.0, 6.0, 0.0));
        assert_eq!(out.frame_coords.col(2), glam::Vec4::new(7.0, 8.0, 9.0, 0.0));
        assert_eq!(
            out.frame_coords.col(3),
            glam::Vec4::new(10.0, 11.0, 12.0, 0.0)
        );
    }

    #[test]
    fn frame_uniforms_perspective_z_range_is_zero_to_one_not_negative_one_to_one() {
        let out = compute_frame_uniforms(&reference_perspective_scene());
        // A point straight down the view axis at the real near/far
        // planes (PERSPECTIVE_Z_NEAR=1.0, Z_FAR_NORMAL=65336.0) must
        // land at clip-space z/w == 0.0 / 1.0 respectively under
        // WebGPU's convention -- -1.0/1.0 under GL's, the exact bug
        // this function's whole job is to avoid (simple.wgsl's own
        // depth-range-contract note). glam's RH view-space convention
        // (`camera::rh`'s own doc: "the negative Z axis pointing
        // forward") puts visible points at *negative* view-space Z;
        // view_mat flips Z (`vec3(1,-1,-1)`), so a world point needs
        // *positive* Z to land in front of the camera after that flip
        // (verified by hand before relying on it, not assumed from
        // the sign alone -- an earlier version of this test got this
        // backwards, caught before committing by deriving it
        // numerically rather than trusting intuition).
        let near_world = glam::Vec4::new(0.0, 0.0, 1.0, 1.0);
        let far_world = glam::Vec4::new(0.0, 0.0, 65336.0, 1.0);
        let near_clip = out.modelviewproj_mat * near_world;
        let far_clip = out.modelviewproj_mat * far_world;
        assert!(
            (near_clip.z / near_clip.w).abs() < 1e-4,
            "expected near-plane NDC z ~= 0.0 (WebGPU convention), got {}",
            near_clip.z / near_clip.w
        );
        assert!(
            ((far_clip.z / far_clip.w) - 1.0).abs() < 1e-4,
            "expected far-plane NDC z ~= 1.0 (WebGPU convention), got {}",
            far_clip.z / far_clip.w
        );
    }

    #[test]
    fn draw_distance_extends_perspective_clip_without_changing_editor_views() {
        let point = glam::Vec4::new(0.0, 0.0, 100_000.0, 1.0);
        let mut scene = reference_perspective_scene();
        let original = compute_frame_uniforms(&scene).modelviewproj_mat * point;
        assert!(original.z > original.w, "original clips at 65336 units");
        scene.far_plane_scale = 2.0;
        let extended = compute_frame_uniforms(&scene).modelviewproj_mat * point;
        assert!(extended.z < extended.w, "2x must retain geometry at 100000 units");
        scene.is_ortho = true;
        let extended_ortho = compute_frame_uniforms(&scene).proj_mat;
        scene.far_plane_scale = 1.0;
        assert_eq!(extended_ortho, compute_frame_uniforms(&scene).proj_mat);
    }

    #[test]
    fn frame_uniforms_perspective_fov_matches_the_real_frustum_edges() {
        // 90-degree FOV, square viewport (fx==fy, aspect==1): RProjZ =
        // tan(45 deg) == 1.0, so the horizontal AND vertical frustum
        // half-angles at any given depth both equal that depth --
        // view-space (depth, depth, -depth) should land exactly on
        // the clip-space x==w / y==w edge (NDC x==1.0, y==1.0).
        // view_mat (`vec3(1,-1,-1)`) leaves X unchanged and flips
        // Y/Z, so the matching world-space point is (depth, -depth,
        // +depth) -- positive world Z, same forward-direction fix as
        // the z-range test above, verified numerically, not assumed.
        let out = compute_frame_uniforms(&reference_perspective_scene());
        let depth = 10.0;
        let edge_world = glam::Vec4::new(depth, -depth, depth, 1.0);
        let edge_clip = out.modelviewproj_mat * edge_world;
        assert!(
            (edge_clip.x / edge_clip.w - 1.0).abs() < 1e-4,
            "expected the 90-degree-FOV horizontal edge at NDC x ~= 1.0, got {}",
            edge_clip.x / edge_clip.w
        );
        assert!(
            (edge_clip.y / edge_clip.w - 1.0).abs() < 1e-4,
            "expected the 90-degree-FOV vertical edge at NDC y ~= 1.0, got {}",
            edge_clip.y / edge_clip.w
        );
    }

    #[test]
    fn frame_uniforms_ortho_path_is_selected_and_z_range_is_zero_to_one() {
        let mut scene = reference_perspective_scene();
        scene.is_ortho = true;
        let out = compute_frame_uniforms(&scene);
        // Same WebGPU-convention check as the perspective test, but
        // for SetOrthoProjection's own real glm::ortho(-RProjZ,
        // +RProjZ, ..., -zFar, +zFar) call -- note the real source
        // passes a *negative* near (-zFar), confirmed to not panic
        // glam's own `directx::orthographic` (unlike `frustum`, its
        // documented panic conditions never require a positive near).
        //
        // Asserts a specific point-to-extreme pairing, not just that
        // the two extremes land somewhere in {0.0, 1.0} in either
        // order (caught on review: an earlier version of this test
        // only checked the sorted range, which is genuinely order-
        // independent but for the wrong reason -- it would still pass
        // if ortho depth came out reversed, mapping the forward
        // direction toward 0 instead of 1; that is not a cosmetic
        // difference, it would make the editor's orthographic views
        // depth-test backwards, back geometry winning under a `Less`
        // compare). `forward_world` (world Z = +65336) is forward
        // under `view_mat`'s real `vec3(1,-1,-1)` Z-flip -- matching
        // the perspective test's own same derivation above -- and
        // must land at NDC z ~= 1.0 (far), not 0.0; `backward_world`
        // must land at ~= 0.0 (near). This project's own real run
        // already produces exactly that pairing (verified empirically
        // before writing this assertion, not assumed from the
        // formula) -- an earlier version of this same test got this
        // backwards once already (caught on a real run, see this
        // test's own prior history), so the fix here is a real,
        // checked assertion, not a guess repeated a second time.
        let forward_world = glam::Vec4::new(0.0, 0.0, 65336.0, 1.0);
        let backward_world = glam::Vec4::new(0.0, 0.0, -65336.0, 1.0);
        let forward_ndc_z = (out.modelviewproj_mat * forward_world).z;
        let backward_ndc_z = (out.modelviewproj_mat * backward_world).z;
        assert!(
            (forward_ndc_z - 1.0).abs() < 1e-3,
            "expected the forward ortho direction (UE Z=+65336) to land at NDC z ~= 1.0 (far), \
             got {forward_ndc_z}"
        );
        assert!(
            backward_ndc_z.abs() < 1e-3,
            "expected the backward ortho direction (UE Z=-65336) to land at NDC z ~= 0.0 \
             (near), got {backward_ndc_z}"
        );
    }

    #[test]
    fn frame_uniforms_wireframe_zfar_changes_the_far_plane() {
        // Real bug, caught on review: an earlier version of this test
        // checked a world point at the real wireframe zFar (131072)
        // against a 1e-3 NDC-z tolerance -- that passes even when
        // is_wireframe_zfar is silently ignored and the matrix always
        // uses 65336, because perspective depth is hyperbolic: with
        // near=1, far=65336, a point at z=131072 already projects to
        // NDC z ~= 1.0000077 (empirically computed before relying on
        // it, not assumed), well inside that tolerance regardless of
        // which real zFar the matrix was built with. Comparing
        // proj_mat directly between the two flag settings sidesteps
        // the whole precision trap: the matrices must differ at all
        // if is_wireframe_zfar has any effect, with no NDC-precision
        // question involved.
        let normal = compute_frame_uniforms(&reference_perspective_scene());
        let mut wireframe_scene = reference_perspective_scene();
        wireframe_scene.is_wireframe_zfar = true;
        let wireframe = compute_frame_uniforms(&wireframe_scene);
        assert_ne!(
            normal.proj_mat, wireframe.proj_mat,
            "expected is_wireframe_zfar to produce a genuinely different projection matrix \
             (different zFar), not an identical one"
        );
    }

    #[test]
    fn frame_uniforms_passes_through_scalar_fields_unmodified() {
        let mut scene = reference_perspective_scene();
        scene.gamma = 2.2;
        scene.light_color_intensity = 1.5;
        scene.light_map_intensity = 4.0;
        let out = compute_frame_uniforms(&scene);
        assert_eq!(out.gamma, 2.2);
        assert_eq!(out.light_color_intensity, 1.5);
        assert_eq!(out.light_map_intensity, 4.0);
        // Hardcoded 1.0 unconditionally -- the real source's DXGI
        // interop branch is Windows-GL-only, unreachable here.
        assert_eq!(out.y_scale, 1.0);
        // Not yet populated; see this function's own doc.
        assert_eq!(out.light_space_mat, glam::Mat4::IDENTITY);
    }

    #[test]
    fn frame_uniforms_byte_size_matches_common_wgsl_and_the_buffer_size_comment() {
        // 8 mat4x4<f32> (64 bytes each) + 4 f32 (4 bytes each) = 528,
        // matching common.wgsl's FrameUniforms exactly -- checked here
        // so RenderLoop::set_scene_node's buffer-size doc comment
        // cannot silently drift from the real struct size if a field
        // is ever added or removed.
        assert_eq!(std::mem::size_of::<FrameUniforms>(), 8 * 64 + 4 * 4);
        assert_eq!(std::mem::size_of::<FrameUniforms>(), 528);
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn set_scene_node_creates_and_writes_a_real_uniform_buffer() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device on this machine");
        let mut loop_state = RenderLoop::new();
        assert_eq!(
            loop_state.frame_uniforms_segment_count(),
            0,
            "no segment should exist before the first set_scene_node call"
        );
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        assert_eq!(loop_state.frame_uniforms_segment_count(), 1);
        let buffer_size = loop_state
            .frame_uniforms_segment(0)
            .expect("expected segment 0 to exist after one set_scene_node call")
            .size();
        assert_eq!(buffer_size, std::mem::size_of::<FrameUniforms>() as u64);
        // Real proof the write actually reached the GPU with the
        // right bytes, not just that create_buffer/write_buffer/
        // submit didn't error (caught on review: an earlier version
        // of this test only submitted an empty encoder and polled,
        // which only proves the device didn't error -- it says
        // nothing about whether the uploaded bytes are what
        // compute_frame_uniforms actually produced, and would not
        // have caught a wrong offset/size in queue.write_buffer's own
        // call, or a bug in the unsafe FrameUniforms-to-bytes
        // reinterpretation that call depends on). Copies the real
        // buffer into a MAP_READ staging buffer and compares the
        // mapped bytes against compute_frame_uniforms's own output
        // computed independently here, byte for byte.
        let expected = compute_frame_uniforms(&reference_perspective_scene());
        let expected_bytes = bytemuck::bytes_of(&expected);
        let readback = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame uniforms readback"),
            size: buffer_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = created
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_buffer_to_buffer(
            loop_state.frame_uniforms_segment(0).unwrap(),
            0,
            &readback,
            0,
            buffer_size,
        );
        created.queue.submit(std::iter::once(encoder.finish()));
        let (tx, rx) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed while mapping the readback buffer");
        rx.recv()
            .expect("map_async callback should have fired")
            .expect("mapping the readback buffer should succeed");
        let mapped_bytes: Vec<u8> = readback
            .slice(..)
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async")
            .to_vec();
        assert_eq!(
            mapped_bytes, expected_bytes,
            "expected the bytes actually uploaded to the GPU buffer to match \
             compute_frame_uniforms's own real output exactly"
        );
        readback.unmap();
        // A second call must append a *new* segment, not reuse the
        // first one -- the real fix this per-segment redesign exists
        // for (RenderLoop::frame_uniforms_segments's own doc has the
        // full real bug reusing a single shared buffer caused once
        // real draw calls existed). `Buffer: Clone + PartialEq`
        // (confirmed against wgpu's own source,
        // `impl_eq_ord_hash_proxy!(Buffer => .inner)`, before relying
        // on it -- an earlier version of this test tried a
        // `global_id()` method that does not exist on wgpu 30.0.1's
        // real `Buffer` at all, caught by actually building it, not
        // assumed from memory of a different wgpu version's API).
        let first_buffer = loop_state.frame_uniforms_segment(0).unwrap().clone();
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        assert_eq!(loop_state.frame_uniforms_segment_count(), 2);
        assert_eq!(
            loop_state.frame_uniforms_segment(0).unwrap(),
            &first_buffer,
            "expected the first segment to still exist, unchanged, after a second \
             set_scene_node call"
        );
        assert_ne!(
            loop_state.frame_uniforms_segment(1).unwrap(),
            &first_buffer,
            "expected the second set_scene_node call to create a genuinely new segment buffer, \
             not reuse the first one -- the real bug this redesign fixes"
        );
    }

    // The real test the review that caught the clear-vs-draw-ordering
    // bug asked for (Finding B): draw.rs's own
    // record_composites_correctly_into_a_shared_unsubmitted_encoder
    // only manually *replicates* lock_frame/unlock_frame's own
    // reasoning -- it proves SimpleLinePipeline::record composites
    // correctly into a hand-built encoder, not that RenderLoop's own
    // real lock/unlock/queue code actually does the right thing. This
    // test instead drives the real production functions end to end:
    // begin_offscreen_frame (the real lock_frame logic, against a
    // caller-owned offscreen texture instead of a real OS-backed
    // surface -- no literal "offscreen surface" exists in wgpu, and a
    // real Surface-backed lock_frame needs a real window, unavailable
    // to a Rust #[test] on macOS), RenderLoop::queue_line (the real
    // Draw2DLine accumulation path), and unlock_frame (the real flush
    // + single combined submit). Only the SceneFrame -> identity
    // matrix substitution below is not the literal real path end to
    // end -- matching the same known-good technique
    // record_composites_correctly_into_a_shared_unsubmitted_encoder's
    // own manual replica already uses, for the same reason: a real
    // perspective SceneFrame's own modelviewproj_mat is not a simple
    // number to predict screen position from by hand, and that is not
    // what this test exists to check (compute_frame_uniforms's own
    // tests already cover that math).
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_flushes_queued_line_draws_through_the_real_lock_unlock_path() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop offscreen test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        // Real lock_frame logic (clear recorded, not submitted).
        // Must come *before* set_scene_node: begin_offscreen_frame
        // clears frame_uniforms_segments at its own start, matching
        // the real engine's own real call order (SetSceneNode always
        // runs between Lock and Unlock, never before Lock) -- an
        // earlier version of this test called set_scene_node first,
        // which begin_offscreen_frame's own clear then silently wiped
        // out, making queue_line drop the line entirely (no segment
        // to tag it with) and the final assertion below fail with the
        // real clear color instead of the real drawn line -- a real
        // bug in this test's own ordering, not in the production
        // code, caught by this test's own failure.
        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        // Real production call: creates frame_uniforms_segments[0]
        // via the same real path a real SetSceneNode call uses.
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        // Overwrite modelviewproj_mat (bytes [256..320), the last of
        // FrameUniforms' five leading Mat4 fields -- proj_mat/
        // view_mat/model_mat/modelview_mat/modelviewproj_mat, each 64
        // bytes) with an identity matrix: diagonal floats at relative
        // offsets 0, 20, 40, 60 (column-major Mat4: col0 row0, col1
        // row1, col2 row2, col3 row3), matching the exact technique
        // draw.rs's own manual replica test already uses, for the
        // same reason -- predictable screen-space geometry instead of
        // a real lens projection's own math.
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );

        // Real Draw2DLine accumulation path, raw screen-space points
        // (not pre-transformed -- queue_line's own doc has the real
        // transform). With reference_perspective_scene()'s fx=fy=100,
        // effective_fov_angle=90 (so aspect=1.0, r_proj_z=tan(45)=1.0,
        // rfx2=rfy2=0.02, fx2=fy2=50.0): P1=(0, 50, 1) transforms to
        // (0.02*1*(0-50), 0.02*1*(50-50), 1) = (-1.0, 0.0, 1.0); P2=
        // (50, 50, 1) transforms to (0.0, 0.0, 1.0) -- a green line
        // spanning NDC x in [-1.0, 0.0] once the identity-matrix-
        // substituted modelviewproj_mat above passes those coords
        // straight through to clip space, the left half of the
        // 64px-wide target (Z is irrelevant: the pipeline has no
        // depth attachment).
        loop_state.queue_line(
            [0.0, 50.0, 1.0],
            [50.0, 50.0, 1.0],
            50.0,
            50.0,
            [0.0, 1.0, 0.0, 1.0],
            0,
        );
        // Real unlock_frame: flushes the queued line into the frame's
        // own still-unsubmitted encoder (Load mode, after the clear),
        // then submits exactly once. present=false: no real surface
        // to present to anyway (FramePresentable::Offscreen), and
        // this matches a real hit-testing-style Unlock(Blit=0) call.
        let did_unlock = unlock_frame(&created, &mut loop_state, false);
        assert!(
            did_unlock,
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        assert_eq!(
            loop_state.counts().presented,
            0,
            "present=false must not count as presented, and Offscreen frames never call \
             queue.present regardless"
        );
        // A second unlock_frame call with no matching lock must report
        // no frame in progress -- proves the first call actually took
        // loop_state.in_progress, not left it behind.
        assert!(!unlock_frame(&created, &mut loop_state, false));

        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render_loop offscreen test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_loop offscreen test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");

        // Left half (inside the queued line's span): must be green --
        // proves RenderLoop::queue_line's real accumulation plus
        // unlock_frame's real flush-then-submit actually reached the
        // GPU, through the real production RenderLoop API, not a
        // manual replica of it.
        let left_pixel = &mapped[8 * 4..8 * 4 + 4];
        assert_eq!(
            left_pixel,
            &[0u8, 255, 0, 255],
            "expected the line queued via RenderLoop::queue_line and flushed by the real \
             unlock_frame to actually render, got {left_pixel:?}"
        );
        // Right half: must still be the real begin_offscreen_frame
        // clear color -- proves the clear (recorded first, same as a
        // real lock_frame) survived the combined submit alongside the
        // later-recorded draw, through the real production code path.
        let right_pixel = &mapped[56 * 4..56 * 4 + 4];
        assert_eq!(
            right_pixel,
            &[0u8, 0, 255, 255],
            "expected begin_offscreen_frame's own clear pass to survive the real unlock_frame's \
             combined submit outside the drawn line's span, got {right_pixel:?}"
        );
        println!(
            "RenderLoop's real begin_offscreen_frame/queue_line/unlock_frame path confirmed \
             empirically to composite a queued line draw correctly on top of its own clear, in \
             one combined submit, on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_queue_tile_renders_a_real_tile_through_the_real_lock_unlock_path() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop tile offscreen test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        // Same real call order and identity-modelviewproj substitution
        // as render_loop_flushes_queued_line_draws_through_the_real_
        // lock_unlock_path above -- that test's own doc has the full
        // reasoning for both.
        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );

        // A real 1x1 opaque white texture: with draw_flags=0 (no
        // PF_Masked/PF_Highlighted), tile.wgsl's own fs_main computes
        // apply_poly_flags(texel, 0) * draw_color == texel * draw_color
        // unchanged (common.wgsl's own apply_poly_flags is a no-op
        // passthrough when draw_flags has neither bit set, confirmed
        // by reading it directly) -- a white texel makes the final
        // pixel exactly draw_color, isolating this test from needing
        // to also reason about texture-color multiplication.
        loop_state.upload_texture(
            &created,
            99,
            1,
            1,
            &[255, 255, 255, 255],
            crate::texture::TextureOptions::default(),
        );

        // Same real rfx2=rfy2=0.02/fx2=fy2=50.0 derivation as the
        // line test above: X=0,XL=50 -> NDC x in [-1.0, 0.0] (left
        // half of the 64px target), matching that test's own P1/P2
        // exactly so both tests share one hand-verified geometry
        // derivation. Y=49.5,YL=1.0 -> NDC y in [-0.01, 0.01],
        // straddling the single render row's own center symmetrically
        // regardless of wgpu's NDC-to-viewport Y-flip convention
        // (unlike the line test, a *filled* quad needs its own Y-span
        // to actually cover that row's center, not just a degenerate
        // zero-height line at it).
        loop_state.queue_tile(TileDrawRequest {
            cache_id: 99,
            x: 0.0,
            y: 49.5,
            xl: 50.0,
            yl: 1.0,
            u: 0.0,
            v: 0.0,
            ul: 1.0,
            vl: 1.0,
            z: 1.0,
            color: [0.0, 1.0, 0.0, 1.0],
            poly_flags: 0,
            u_scale: 1.0,
            v_scale: 1.0,
            texture_alpha: None,
            fx2: 50.0,
            fy2: 50.0,
        });
        let did_unlock = unlock_frame(&created, &mut loop_state, false);
        assert!(
            did_unlock,
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render_loop tile offscreen test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_loop tile offscreen test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");

        let left_pixel = &mapped[8 * 4..8 * 4 + 4];
        assert_eq!(
            left_pixel,
            &[0u8, 255, 0, 255],
            "expected the tile queued via RenderLoop::queue_tile and flushed by the real \
             unlock_frame to actually render, got {left_pixel:?}"
        );
        let right_pixel = &mapped[56 * 4..56 * 4 + 4];
        assert_eq!(
            right_pixel,
            &[0u8, 0, 255, 255],
            "expected begin_offscreen_frame's own clear pass to survive outside the drawn \
             tile's span, got {right_pixel:?}"
        );
        println!(
            "RenderLoop's real upload_texture/queue_tile/unlock_frame path confirmed \
             empirically to composite a queued tile draw correctly on top of its own clear, on \
             adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_mid_frame_texture_reupload_does_not_retroactively_change_earlier_queued_draws() {
        // The real regression test flush_pending_batches exists for
        // (this crate's own todo list: "re-upload/bRealtimeChanged
        // in-place update path"). Caught on review before Info.
        // bRealtimeChanged-triggered re-upload was ever wired through
        // any real caller, not discovered after it shipped: this
        // crate's own BatchPayload stores a cache_id, resolved against
        // self.texture_cache only later, at actual dispatch time
        // (dispatch_batches's own doc). Without a real flush-before-
        // replace safeguard (SetTexture.cpp:508-515's own real
        // "Shaders[ActiveProgram]->Flush(false);", quoted in flush_
        // pending_batches's own doc), re-uploading a texture under the
        // SAME cache_id mid-frame would let an EARLIER-queued draw
        // retroactively pick up the LATER re-upload's new content.
        // This test queues a real tile against cache_id 99 while it is
        // still red, re-uploads cache_id 99 as blue, then queues a
        // SECOND real tile against the same cache_id 99 -- the
        // earlier tile must still read back red, the later one blue.
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop mid-frame reupload offscreen test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        begin_offscreen_frame(
            &created,
            &mut loop_state,
            &render_target,
            wgpu::Color::GREEN,
        );
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );

        // Same real white draw_color convention as the plain tile test
        // above -- isolates this test from needing to also reason
        // about texture-color multiplication, white * texel == texel.
        loop_state.upload_texture(
            &created,
            99,
            1,
            1,
            &[255, 0, 0, 255],
            crate::texture::TextureOptions::default(),
        );
        // Same real X=0,XL=50 -> NDC x in [-1.0, 0.0] (left half)
        // geometry as render_loop_queue_tile_renders_a_real_tile_
        // through_the_real_lock_unlock_path's own hand-verified
        // derivation above.
        loop_state.queue_tile(TileDrawRequest {
            cache_id: 99,
            x: 0.0,
            y: 49.5,
            xl: 50.0,
            yl: 1.0,
            u: 0.0,
            v: 0.0,
            ul: 1.0,
            vl: 1.0,
            z: 1.0,
            color: [1.0, 1.0, 1.0, 1.0],
            poly_flags: 0,
            u_scale: 1.0,
            v_scale: 1.0,
            texture_alpha: None,
            fx2: 50.0,
            fy2: 50.0,
        });

        // Real mid-frame re-upload under the SAME cache_id -- the one
        // call this whole test exists to prove is safe. Must trigger
        // RenderLoop::flush_pending_batches internally (cache_id 99 is
        // already resident), dispatching the tile queued above using
        // the still-red texture before this call's own blue bytes ever
        // reach self.texture_cache.
        loop_state.upload_texture(
            &created,
            99,
            1,
            1,
            &[0, 0, 255, 255],
            crate::texture::TextureOptions::default(),
        );

        // Same real symmetric formula as the left half, X=50,XL=50 ->
        // NDC x in [0.0, 1.0] (right half): rfx2*(px-fx2) with
        // rfx2=0.02, fx2=50.0 gives 0.02*(50-50)=0 at the left edge
        // and 0.02*(100-50)=1.0 at the right edge.
        loop_state.queue_tile(TileDrawRequest {
            cache_id: 99,
            x: 50.0,
            y: 49.5,
            xl: 50.0,
            yl: 1.0,
            u: 0.0,
            v: 0.0,
            ul: 1.0,
            vl: 1.0,
            z: 1.0,
            color: [1.0, 1.0, 1.0, 1.0],
            poly_flags: 0,
            u_scale: 1.0,
            v_scale: 1.0,
            texture_alpha: None,
            fx2: 50.0,
            fy2: 50.0,
        });

        loop_state.clear_texture_cache(&created);
        assert!(
            !loop_state.is_texture_cached(99),
            "renderer flush must evict the resident texture after draining queued draws"
        );

        let did_unlock = unlock_frame(&created, &mut loop_state, false);
        assert!(
            did_unlock,
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render_loop mid-frame reupload offscreen test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_loop mid-frame reupload offscreen test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");

        let left_pixel = &mapped[8 * 4..8 * 4 + 4];
        assert_eq!(
            left_pixel,
            &[255u8, 0, 0, 255],
            "expected the EARLIER-queued tile (left half) to still read back red -- the texture \
             it referenced at queue time, not the blue it was later re-uploaded as mid-frame, \
             got {left_pixel:?}"
        );
        let right_pixel = &mapped[56 * 4..56 * 4 + 4];
        assert_eq!(
            right_pixel,
            &[0u8, 0, 255, 255],
            "expected the LATER-queued tile (right half), queued after the mid-frame re-upload, \
             to read back blue, got {right_pixel:?}"
        );
        println!(
            "RenderLoop::flush_pending_batches confirmed empirically: a real mid-frame texture \
             re-upload under the same cache_id does not retroactively change an earlier-queued \
             draw's own already-resolved texture content -- earlier geometry stayed red, later \
             geometry became blue, on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_queue_point_renders_a_real_point_through_the_real_lock_unlock_path() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop point offscreen test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        // Same real call order and identity-modelviewproj substitution
        // as render_loop_flushes_queued_line_draws_through_the_real_
        // lock_unlock_path above.
        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );

        // Same real rfx2=rfy2=0.02/fx2=fy2=50.0 derivation as the
        // line/tile tests above. X1=0.5,X2=49.5 -> (after the real
        // +-0.5 inset/expansion point_quad_corners applies) NDC x in
        // [-1.0, 0.0], the same left-half span every other offscreen
        // test in this file uses, not a coincidence: X1-0.5=0,
        // X2+0.5=50, matching the line test's own raw P1.X=0/P2.X=50
        // exactly. Y1=Y2=50 -> Y1-0.5=49.5/Y2+0.5=50.5, straddling the
        // single render row's own center the same way the tile test's
        // own Y=49.5/YL=1.0 does. Hand-computed independently (scratch
        // Python) before relying on it: top_left=(-1.0,-0.01,1),
        // top_right=(0.0,-0.01,1), bottom_right=(0.0,0.01,1),
        // bottom_left=(-1.0,0.01,1).
        loop_state.queue_point(0.5, 50.0, 49.5, 50.0, 1.0, 50.0, 50.0, [0.0, 1.0, 0.0], 0);
        let did_unlock = unlock_frame(&created, &mut loop_state, false);
        assert!(
            did_unlock,
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render_loop point offscreen test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_loop point offscreen test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");

        let left_pixel = &mapped[8 * 4..8 * 4 + 4];
        assert_eq!(
            left_pixel,
            &[0u8, 255, 0, 255],
            "expected the point queued via RenderLoop::queue_point and flushed by the real \
             unlock_frame to actually render, got {left_pixel:?}"
        );
        let right_pixel = &mapped[56 * 4..56 * 4 + 4];
        assert_eq!(
            right_pixel,
            &[0u8, 0, 255, 255],
            "expected begin_offscreen_frame's own clear pass to survive outside the drawn \
             point's span, got {right_pixel:?}"
        );
        println!(
            "RenderLoop's real queue_point/unlock_frame path confirmed empirically to \
             composite a queued point draw correctly on top of its own clear, on adapter {:?} \
             backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    #[test]
    fn flash_quad_corners_cover_the_viewport_at_any_size() {
        // scene_rfx2_rfy2 with effective_fov 90 gives RProjZ = 1 and
        // aspect = fy / fx (XOpenGL.cpp:1820). flash_quad_corners scales by
        // the viewport size, which cancels against rfx2/rfy2, so the corners
        // are (+-1, +-aspect, 1) for any size. A square and a wide viewport:
        // a viewport term that fails to cancel shows up as a corner mismatch.
        let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
        for (fx, fy) in [(100.0_f32, 100.0_f32), (200.0, 100.0)] {
            let scene = SceneFrame {
                fx,
                fy,
                ..reference_perspective_scene()
            };
            let (rfx2, rfy2) = scene_rfx2_rfy2(&scene);
            let aspect = fy / fx;
            let c = draw::flash_quad_corners(rfx2, rfy2, fx, fy);
            let check = |name: &str, got: [f32; 3], want: [f32; 3]| {
                assert!(
                    close(got, want),
                    "fx={fx} fy={fy} {name}: got {got:?}, want {want:?}"
                );
            };
            check("top_left", c.top_left, [-1.0, -aspect, 1.0]);
            check("top_right", c.top_right, [1.0, -aspect, 1.0]);
            check("bottom_right", c.bottom_right, [1.0, aspect, 1.0]);
            check("bottom_left", c.bottom_left, [-1.0, aspect, 1.0]);
        }
    }

    #[test]
    fn queue_end_flash_without_an_open_frame_queues_nothing_and_reports_false() {
        // The C++ caller counts and logs only a true return, so a rejected
        // flash must return false and leave no batch or segment behind.
        // last_scene is set, so only the open-frame gate can reject it.
        let mut loop_state = RenderLoop::new();
        loop_state.last_scene = Some(reference_perspective_scene());
        assert!(!loop_state.queue_end_flash([1.0, 0.0, 0.0, 0.5]));
        assert!(loop_state.batches.is_empty());
        assert_eq!(loop_state.frame_uniforms_segment_count(), 0);
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_2d_point_in_a_frame_without_set_scene_node_matches_the_frame_that_set_it() {
        // XOpenGL reuses the last SetSceneNode projection for 2D draws in
        // frames that skip DrawWorld. Frame 2 never calls set_scene_node, so
        // its point must render exactly as frame 1's point did. Before the
        // frame-start seed, frame 2 silently dropped the point.
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop 2D cross-frame test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let draw_point = |loop_state: &mut RenderLoop| {
            loop_state.queue_point(0.5, 50.0, 49.5, 50.0, 1.0, 50.0, 50.0, [0.0, 1.0, 0.0], 0);
        };

        // Frame 1 sets the scene and draws the point.
        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        draw_point(&mut loop_state);
        assert!(
            unlock_frame(&created, &mut loop_state, false),
            "expected unlock_frame to end frame 1"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");
        let frame_with_scene = read_64px_row(&created, &render_target);

        // Frame 2 never calls set_scene_node; it inherits frame 1's projection.
        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        draw_point(&mut loop_state);
        assert!(
            unlock_frame(&created, &mut loop_state, false),
            "expected unlock_frame to end frame 2"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");
        let frame_without_scene = read_64px_row(&created, &render_target);

        let is_green = |px: &[u8; 4]| px[1] >= 250 && px[0] <= 5 && px[2] <= 5;
        let green_in_frame_1 = frame_with_scene
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| is_green(px))
            .count();
        assert!(
            green_in_frame_1 > 0,
            "frame 1 point must cover at least one pixel, or this test proves nothing"
        );
        assert_eq!(
            frame_without_scene, frame_with_scene,
            "a 2D point drawn in a frame without set_scene_node must match the frame that set it"
        );
    }

    /// Clears a 64x1 target to blue, queues one EndFlash quad through the
    /// real `set_scene_node` projection (no matrix substitution: XOpenGL's
    /// simple shader also applies `modelviewprojMat`, DrawSimple_GLSL.cpp:38),
    /// and returns the row as RGBA8 bytes.
    fn flash_row_over_blue_clear(color: [f32; 4]) -> Vec<u8> {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop end_flash blend test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        assert!(
            loop_state.queue_end_flash(color),
            "expected queue_end_flash to queue with a scene and an open frame"
        );
        assert!(
            unlock_frame(&created, &mut loop_state, false),
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        read_64px_row(&created, &render_target)
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_end_flash_blends_fog_over_the_frame_with_one_minus_src_alpha() {
        // Fog (1,0,0) at alpha 0.5 over the blue clear. PF_Highlighted is
        // (One, OneMinusSrcAlpha), so dst = src + dst * (1 - a) = (1, 0, 0.5).
        // A SrcAlpha blend would give (0.5, 0, 0.5); ignoring alpha, (1, 0, 0).
        // Every pixel, including the edges at x=0 and x=63, must be covered.
        let row = flash_row_over_blue_clear([1.0, 0.0, 0.0, 0.5]);
        for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
            assert!(
                px[0] >= 253 && px[1] <= 2 && (126..=130).contains(&px[2]),
                "pixel {x} expected fog-over-blue (255, 0, ~128), got {px:?}"
            );
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_end_flash_with_zero_fog_halves_the_frame_at_alpha_half() {
        // Zero fog at alpha 0.5: dst = 0 + dst * (1 - 0.5) = (0, 0, ~128).
        // Confirms the blend multiplies the frame rather than replacing it.
        let row = flash_row_over_blue_clear([0.0, 0.0, 0.0, 0.5]);
        for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
            assert!(
                px[0] <= 2 && px[1] <= 2 && (126..=130).contains(&px[2]),
                "pixel {x} expected blue halved to (0, 0, ~128), got {px:?}"
            );
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_end_flash_without_set_scene_node_this_frame_uses_last_scene() {
        // DrawWorld can be skipped on a frame while EndFlash still fires.
        // The previous frame's SetSceneNode projection is what XOpenGL reuses
        // (stored RProjZ), so the flash must still queue and blend here.
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop end_flash last_scene test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        // Frame 1 sets a 60-degree scene, then ends. This records last_scene.
        // RProjZ = tan(30 deg) ~= 0.577: the real projection maps the flash
        // quad corners to NDC +-1 exactly; identity would not.
        let mut scene = reference_perspective_scene();
        scene.effective_fov_angle = 60.0;
        scene.viewport_fov_angle = 60.0;
        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(&created.device, &created.queue, &scene);
        assert!(
            unlock_frame(&created, &mut loop_state, false),
            "expected unlock_frame to end frame 1"
        );

        // Frame 2 has no set_scene_node. The frame-start seed must give the
        // flash frame 1's real projection. At 60 degrees RProjZ ~= 0.577, so
        // an identity matrix would leave the screen edges blue; the real
        // projection covers every pixel. No test-side matrix override.
        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        assert!(
            loop_state.queue_end_flash([1.0, 0.0, 0.0, 0.5]),
            "expected queue_end_flash to queue from the frame-start seed"
        );
        assert!(
            unlock_frame(&created, &mut loop_state, false),
            "expected unlock_frame to end frame 2"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let row = read_64px_row(&created, &render_target);
        for x in 0..64 {
            let px = &row[x * 4..x * 4 + 4];
            assert!(
                px[0] >= 253 && px[1] <= 2 && (126..=130).contains(&px[2]),
                "pixel {x} expected fog-over-blue (255, 0, ~128), got {px:?}"
            );
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_queue_triangles_renders_a_real_mesh_through_the_real_lock_unlock_path() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop triangles offscreen test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        // Same real call order and identity-modelviewproj substitution
        // as the tile/point tests above -- light_color_intensity at
        // byte 520 set to 1.0 (neutral), same real reasoning as
        // gouraud_pipeline_renders_a_real_textured_triangle_mesh_
        // into_an_offscreen_texture's own doc (draw.rs).
        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            520,
            &1.0f32.to_le_bytes(),
        );
        loop_state.upload_texture(
            &created,
            99,
            1,
            1,
            &[255, 0, 0, 255],
            crate::texture::TextureOptions::default(),
        );

        // Real GouraudVertex coords pass straight through to
        // modelviewproj_mat with no RFX2/FX2 screen-to-clip transform
        // at all (unlike Tile/Point/Line) -- queue_triangles' own doc
        // and GouraudVertex's own doc both have the full real
        // citation for why. Direct NDC quad (two triangles, matching
        // the real BufferVert's own per-vertex extraction shape):
        // left half of the 64px target, same established visual
        // convention as every other RenderLoop end-to-end test here.
        let light_color = [1.0, 1.0, 1.0, 1.0];
        let fog_color = [0.0, 0.0, 0.0, 0.0];
        let vertices = [
            draw::GouraudVertexInput {
                coords: [-1.0, -1.0, 0.0],
                tex_coords: [0.0, 1.0],
                light_color,
                fog_color,
            },
            draw::GouraudVertexInput {
                coords: [0.0, -1.0, 0.0],
                tex_coords: [1.0, 1.0],
                light_color,
                fog_color,
            },
            draw::GouraudVertexInput {
                coords: [0.0, 1.0, 0.0],
                tex_coords: [1.0, 0.0],
                light_color,
                fog_color,
            },
            draw::GouraudVertexInput {
                coords: [-1.0, -1.0, 0.0],
                tex_coords: [0.0, 1.0],
                light_color,
                fog_color,
            },
            draw::GouraudVertexInput {
                coords: [0.0, 1.0, 0.0],
                tex_coords: [1.0, 0.0],
                light_color,
                fog_color,
            },
            draw::GouraudVertexInput {
                coords: [-1.0, 1.0, 0.0],
                tex_coords: [0.0, 0.0],
                light_color,
                fog_color,
            },
        ];
        loop_state.queue_triangles(
            TrianglesDrawRequest {
                cache_id: 99,
                poly_flags: 0,
                u_scale: 1.0,
                v_scale: 1.0,
                texture_alpha: None,
                diffuse: None,
            },
            &vertices,
        );
        let did_unlock = unlock_frame(&created, &mut loop_state, false);
        assert!(
            did_unlock,
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render_loop triangles offscreen test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_loop triangles offscreen test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");

        let left_pixel = &mapped[8 * 4..8 * 4 + 4];
        assert_eq!(
            left_pixel,
            &[255u8, 0, 0, 255],
            "expected the mesh queued via RenderLoop::queue_triangles and flushed by the real \
             unlock_frame to actually render, got {left_pixel:?}"
        );
        let right_pixel = &mapped[56 * 4..56 * 4 + 4];
        assert_eq!(
            right_pixel,
            &[0u8, 0, 255, 255],
            "expected begin_offscreen_frame's own clear pass to survive outside the drawn \
             mesh's span, got {right_pixel:?}"
        );
        println!(
            "RenderLoop's real upload_texture/queue_triangles/unlock_frame path confirmed \
             empirically to composite a queued triangle mesh draw correctly on top of its own \
             clear, on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_queue_complex_surface_renders_a_real_surface_through_the_real_lock_unlock_path()
    {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop complex offscreen test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        let newest_segment = loop_state.frame_uniforms_segment_count() - 1;
        created.queue.write_buffer(
            loop_state.frame_uniforms_segment(newest_segment).unwrap(),
            256,
            &identity_diagonal,
        );
        created.queue.write_buffer(
            loop_state.frame_uniforms_segment(newest_segment).unwrap(),
            520,
            &1.0f32.to_le_bytes(),
        );
        loop_state.upload_texture(
            &created,
            99,
            1,
            1,
            &[255, 0, 0, 255],
            crate::texture::TextureOptions::default(),
        );

        // No real light-map/fog-map (request.light_map/fog_map both
        // None below) -- deliberately exercises RenderLoop::dummy_
        // texture's own real lazy-creation path, not just the
        // already-proven-elsewhere real-texture path. Same trivial
        // identity x_axis/y_axis UV mapping as the draw.rs-level
        // ComplexPipeline test above (a 1x1 texture makes the exact
        // UV value irrelevant to the sampled color).
        let vertices = [
            draw::ComplexVertexInput {
                coords: [-1.0, -1.0, 0.0],
            },
            draw::ComplexVertexInput {
                coords: [0.0, -1.0, 0.0],
            },
            draw::ComplexVertexInput {
                coords: [0.0, 1.0, 0.0],
            },
            draw::ComplexVertexInput {
                coords: [-1.0, -1.0, 0.0],
            },
            draw::ComplexVertexInput {
                coords: [0.0, 1.0, 0.0],
            },
            draw::ComplexVertexInput {
                coords: [-1.0, 1.0, 0.0],
            },
        ];
        loop_state.queue_complex_surface(
            ComplexSurfaceDrawRequest {
                diffuse: ComplexTextureLayer {
                    cache_id: 99,
                    u_scale: 1.0,
                    v_scale: 1.0,
                    pan_x: 0.0,
                    pan_y: 0.0,
                },
                light_map: None,
                fog_map: None,
                poly_flags: 0,
                texture_fields: Some((1.0, 0.0, 1.0)),
                c_alpha: 255,
                x_axis: [1.0, 0.0, 0.0, 0.0],
                y_axis: [0.0, 1.0, 0.0, 0.0],
            },
            &vertices,
        );
        let did_unlock = unlock_frame(&created, &mut loop_state, false);
        assert!(
            did_unlock,
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render_loop complex offscreen test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_loop complex offscreen test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");

        let left_pixel = &mapped[8 * 4..8 * 4 + 4];
        assert_eq!(
            left_pixel,
            &[255u8, 0, 0, 255],
            "expected the surface queued via RenderLoop::queue_complex_surface and flushed by \
             the real unlock_frame to actually render (including the real dummy-texture path \
             for the absent light-map/fog-map), got {left_pixel:?}"
        );
        let right_pixel = &mapped[56 * 4..56 * 4 + 4];
        assert_eq!(
            right_pixel,
            &[0u8, 0, 255, 255],
            "expected begin_offscreen_frame's own clear pass to survive outside the drawn \
             surface's span, got {right_pixel:?}"
        );
        println!(
            "RenderLoop's real upload_texture/queue_complex_surface/unlock_frame path (no real \
             light-map/fog-map -- exercising the real dummy-texture path) confirmed \
             empirically to composite a queued complex surface draw correctly on top of its \
             own clear, on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    // The real regression test the ordered Vec<Batch> design exists
    // for (this crate's own todo list: "use one ordered Vec<Batch...>
    // ... not separate per-primitive-type queues flushed in a fixed
    // order -- interleaved real draw calls must composite in real
    // call order"). Queues a tile FIRST, then a line SECOND, both
    // opaque, both covering the identical screen-space region --
    // real call order means the line (queued later) must win the
    // overlap, painting over the tile, not the other way around. A
    // hypothetical fixed-kind-order flush (all tiles, then all lines,
    // or vice versa, regardless of real queue order) would get this
    // backwards for exactly this input. Negative control: temporarily
    // sorted RenderLoop::batches by kind (Lines before Tiles) before
    // the flush loop, confirmed this test then fails (red, not
    // green), reverted.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_composites_interleaved_line_and_tile_draws_in_real_call_order() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop interleave offscreen test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );
        loop_state.upload_texture(
            &created,
            99,
            1,
            1,
            &[255, 255, 255, 255],
            crate::texture::TextureOptions::default(),
        );

        // Queued first: an opaque RED tile, same geometry as render_
        // loop_queue_tile_renders_a_real_tile_through_the_real_lock_
        // unlock_path above (NDC x in [-1.0, 0.0], y straddling 0).
        loop_state.queue_tile(TileDrawRequest {
            cache_id: 99,
            x: 0.0,
            y: 49.5,
            xl: 50.0,
            yl: 1.0,
            u: 0.0,
            v: 0.0,
            ul: 1.0,
            vl: 1.0,
            z: 1.0,
            color: [1.0, 0.0, 0.0, 1.0],
            poly_flags: 0,
            u_scale: 1.0,
            v_scale: 1.0,
            texture_alpha: None,
            fx2: 50.0,
            fy2: 50.0,
        });
        // Queued second: an opaque GREEN line covering the identical
        // NDC x in [-1.0, 0.0] region (same P1/P2 as the plain line
        // test above). Both SimpleLinePipeline and TilePipeline use
        // blend: None (replace, not blend) -- whichever actually
        // renders *last* wins the overlap outright, an unambiguous
        // test oracle for real call-order compositing.
        loop_state.queue_line(
            [0.0, 50.0, 1.0],
            [50.0, 50.0, 1.0],
            50.0,
            50.0,
            [0.0, 1.0, 0.0, 1.0],
            0,
        );
        let did_unlock = unlock_frame(&created, &mut loop_state, false);
        assert!(did_unlock);
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render_loop interleave offscreen test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_loop interleave offscreen test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");

        let overlap_pixel = &mapped[8 * 4..8 * 4 + 4];
        assert_eq!(
            overlap_pixel,
            &[0u8, 255, 0, 255],
            "expected the line (queued SECOND) to win the overlap with the tile (queued \
             FIRST), proving real call order, not primitive kind, decides final compositing; \
             got {overlap_pixel:?} -- red here would mean tiles are being flushed after lines \
             regardless of real queue order"
        );
        println!(
            "RenderLoop confirmed empirically to composite interleaved tile-then-line draws in \
             real call order (the line queued second wins the overlap), on adapter {:?} \
             backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    // The real regression test the per-segment redesign exists for:
    // two SetSceneNode calls in one frame, each with a genuinely
    // different modelviewproj_mat, with one line queued under each --
    // proving each line is drawn with *its own* segment's matrices,
    // not whichever SetSceneNode call happened to run last (the real
    // bug this redesign fixes: RenderLoop::frame_uniforms_segments's
    // own doc has the full reasoning).
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_draws_each_queued_line_with_its_own_segments_matrices() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("multi-segment test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        // Real lock_frame logic, clear BLACK (distinct from both
        // lines' own real colors below).
        begin_offscreen_frame(
            &created,
            &mut loop_state,
            &render_target,
            wgpu::Color::BLACK,
        );

        // Segment 0: identity modelviewproj_mat (same real technique
        // as render_loop_flushes_queued_line_draws_through_the_real_
        // lock_unlock_path above).
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );
        // Green line queued under segment 0: P1=(0,50,1), P2=(50,50,1)
        // -> pre-matrix coords (-1,0,1)-(0,0,1) (same real derivation
        // as the single-segment test above) -> under identity, spans
        // NDC x in [-1.0, 0.0] (left half, pixels 0-31).
        loop_state.queue_line(
            [0.0, 50.0, 1.0],
            [50.0, 50.0, 1.0],
            50.0,
            50.0,
            [0.0, 1.0, 0.0, 1.0],
            0,
        );

        // Segment 1: a genuinely different modelviewproj_mat -- same
        // identity diagonal except m00 = -1.0 instead of 1.0 (flips X
        // only; m33 stays 1.0, so the homogeneous divide is still by
        // w=1, not also flipped -- confirmed by hand before relying
        // on it: a point at pre-matrix x=-1 maps to x=-1*-1=1, a point
        // at x=0 maps to x=0*-1=0, so a line spanning [-1,0] under
        // identity spans [0,1] under this matrix instead).
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut x_flip_diagonal = identity_diagonal;
        x_flip_diagonal[0..4].copy_from_slice(&(-1.0f32).to_le_bytes());
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &x_flip_diagonal,
        );
        // Red line queued under segment 1: the exact same raw screen
        // coords as the green line above -- only the segment's own
        // matrix differs, isolating this test to that one real
        // variable. Under the X-flip matrix, spans NDC x in [0.0,
        // 1.0] (right half, pixels 32-63).
        loop_state.queue_line(
            [0.0, 50.0, 1.0],
            [50.0, 50.0, 1.0],
            50.0,
            50.0,
            [1.0, 0.0, 0.0, 1.0],
            0,
        );

        unlock_frame(&created, &mut loop_state, false);
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("multi-segment test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("multi-segment test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");

        let left_pixel = &mapped[8 * 4..8 * 4 + 4];
        assert_eq!(
            left_pixel,
            &[0u8, 255, 0, 255],
            "expected the segment-0 (identity matrix) line to render green in the left half, \
             got {left_pixel:?} -- a wrong value here means it was drawn with the wrong \
             segment's matrix"
        );
        let right_pixel = &mapped[56 * 4..56 * 4 + 4];
        assert_eq!(
            right_pixel,
            &[255u8, 0, 0, 255],
            "expected the segment-1 (X-flip matrix) line to render red in the right half, got \
             {right_pixel:?} -- a wrong value here means it was drawn with the wrong segment's \
             matrix"
        );
        println!(
            "RenderLoop confirmed empirically to draw each queued line with its own real \
             segment's matrices, not whichever SetSceneNode call happened to run last, on \
             adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    // The real regression test the MAX_DRAWS chunking fix exists for:
    // queues draw::MAX_DRAWS (256) "filler" lines, all landing on the
    // left half of the target, forcing unlock_frame's own flush to
    // chunk -- then one more line (the 257th, the real first line of
    // the second chunk) at a distinct, non-overlapping position.
    // Proves the 257th line actually renders (an earlier version of
    // this crate's own flush logic silently dropped every line past
    // MAX_DRAWS in a given segment -- caught on review, fixed, this
    // is the real regression test for that fix, not present before).
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn render_loop_chunks_more_than_max_draws_lines_instead_of_dropping_them() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("max-draws chunking test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        begin_offscreen_frame(
            &created,
            &mut loop_state,
            &render_target,
            wgpu::Color::BLACK,
        );
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );
        // draw::MAX_DRAWS (256, private to the draw module) filler
        // lines, all P1=(0,50,1)-P2=(50,50,1) (left half, NDC x in
        // [-1.0, 0.0], same real derivation as the other RenderLoop
        // tests above) -- forces exactly one chunk flush inside
        // unlock_frame.
        for _ in 0..draw::MAX_DRAWS {
            loop_state.queue_line(
                [0.0, 50.0, 1.0],
                [50.0, 50.0, 1.0],
                50.0,
                50.0,
                [0.0, 0.0, 1.0, 1.0],
                0,
            );
        }
        // The 257th line: P1=(50,50,1)-P2=(100,50,1) -> NDC x in
        // [0.0, 1.0] (right half, hand-verified independently before
        // relying on it, not assumed from the left-half case alone),
        // a genuinely different, non-overlapping position from every
        // filler line above.
        loop_state.queue_line(
            [50.0, 50.0, 1.0],
            [100.0, 50.0, 1.0],
            50.0,
            50.0,
            [0.0, 1.0, 0.0, 1.0],
            0,
        );
        unlock_frame(&created, &mut loop_state, false);
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("max-draws chunking test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("max-draws chunking test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");

        let filler_pixel = &mapped[8 * 4..8 * 4 + 4];
        assert_eq!(
            filler_pixel,
            &[0u8, 0, 255, 255],
            "expected a filler-line pixel (left half) to read back blue, got {filler_pixel:?}"
        );
        let chunked_pixel = &mapped[56 * 4..56 * 4 + 4];
        assert_eq!(
            chunked_pixel,
            &[0u8, 255, 0, 255],
            "expected the 257th line (the real first line of the second chunk) to actually \
             render green, got {chunked_pixel:?} -- a black (clear-color) result here would \
             mean lines past MAX_DRAWS are still being silently dropped"
        );
        println!(
            "RenderLoop confirmed empirically to chunk more than MAX_DRAWS queued lines into \
             multiple record() calls instead of dropping the excess, on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    #[test]
    fn windows_prefers_hardware_dx12_then_vulkan_and_keeps_software_renderers_last() {
        use wgpu::{Backend, DeviceType};
        let rank = |name: &str, vendor, device, kind, backend| {
            windows_adapter_rank(name, vendor, device, kind, backend)
        };
        let mut adapters = [
            (
                "Microsoft Basic Render Driver",
                rank(
                    "Microsoft Basic Render Driver",
                    0x1414,
                    0x8c,
                    DeviceType::Cpu,
                    Backend::Dx12,
                ),
            ),
            // OpenGL over the D3D12 software rasterizer reports itself as "Other".
            (
                "GL on WARP",
                rank(
                    "D3D12 (Microsoft Basic Render Driver)",
                    0,
                    0,
                    DeviceType::Other,
                    Backend::Gl,
                ),
            ),
            (
                "integrated Vulkan",
                rank(
                    "Intel(R) UHD Graphics",
                    0x8086,
                    0x9a49,
                    DeviceType::IntegratedGpu,
                    Backend::Vulkan,
                ),
            ),
            (
                "discrete GL",
                rank(
                    "NVIDIA GeForce RTX 4070/PCIe/SSE2",
                    0x10de,
                    0x2786,
                    DeviceType::Other,
                    Backend::Gl,
                ),
            ),
            (
                "discrete Vulkan",
                rank(
                    "NVIDIA GeForce RTX 4070",
                    0x10de,
                    0x2786,
                    DeviceType::DiscreteGpu,
                    Backend::Vulkan,
                ),
            ),
            (
                "integrated DX12",
                rank(
                    "Intel(R) UHD Graphics",
                    0x8086,
                    0x9a49,
                    DeviceType::IntegratedGpu,
                    Backend::Dx12,
                ),
            ),
            (
                "discrete DX12",
                rank(
                    "NVIDIA GeForce RTX 4070",
                    0x10de,
                    0x2786,
                    DeviceType::DiscreteGpu,
                    Backend::Dx12,
                ),
            ),
            (
                "virtual DX12",
                rank(
                    "Parallels Display Adapter (WDDM)",
                    0x1ab8,
                    0x10,
                    DeviceType::VirtualGpu,
                    Backend::Dx12,
                ),
            ),
        ];
        adapters.sort_by_key(|(_, rank)| *rank);
        let order: Vec<&str> = adapters.iter().map(|(label, _)| *label).collect();
        assert_eq!(
            order,
            [
                "discrete DX12",
                "discrete Vulkan",
                "integrated DX12",
                "integrated Vulkan",
                "virtual DX12",
                "discrete GL",
                "Microsoft Basic Render Driver",
                "GL on WARP",
            ]
        );
        assert!(
            rank(
                "llvmpipe (LLVM 17.0.6, 256 bits)",
                0x10005,
                0,
                DeviceType::Other,
                Backend::Vulkan
            )
            .software
        );
    }

    // Needs a real GPU adapter. CI runners (ci.yml) have none. Run with
    // `cargo test -p hp2-wgpu -- --ignored`. Don't make it pass when no
    // adapter is found: that would hide real failures on machines that
    // do have one.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn request_adapter_sync_finds_a_real_adapter_on_this_machine() {
        let result = request_adapter_sync(BackendChoice::Auto);
        assert!(
            result.is_some(),
            "expected a real GPU adapter to be available"
        );
        let (name, backend) = result.unwrap();
        assert!(!name.is_empty(), "adapter name should not be empty");
        println!("found adapter {name:?} backend {}", backend_name(backend));
    }

    // Same #[ignore] reasoning as above. Proves genuine device
    // communication, not just that a handle type-checks: device.limits()
    // is asserted equal to the adapter's own limits (not merely nonzero
    // -- a nonzero check alone would pass for the fixed Limits::default()
    // baseline too, proving nothing hardware-specific), and a real (if
    // empty) command buffer is submitted and polled for actual
    // completion.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn create_device_sync_produces_a_working_device() {
        let result = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>);
        assert!(result.is_some(), "expected a real device to be created");
        let created = result.unwrap();
        assert!(!created.adapter_name.is_empty());
        assert_eq!(
            created.device.limits(),
            created.adapter_limits,
            "the device must report exactly the limits it was created with"
        );
        let encoder = created
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        created.queue.submit(std::iter::once(encoder.finish()));
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        println!(
            "created device on adapter {:?} backend {}, max_texture_dimension_2d={}, \
             TEXTURE_COMPRESSION_BC granted={}",
            created.adapter_name,
            backend_name(created.backend),
            created.adapter_limits.max_texture_dimension_2d,
            created
                .device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
        );
    }

    // Proves an explicit BackendChoice is genuinely honored end to
    // end, not silently treated as Auto -- discriminates correctly
    // on this machine regardless of whether a real GL adapter exists
    // here or not (caught on review: an earlier version of this test
    // used `BackendChoice::Metal`, which this machine's `Auto` would
    // also pick, so it could not tell "the choice was honored" apart
    // from "Auto happened to land on the same backend anyway"; a
    // second version then tried `enumerate_adapters` to work around
    // that, more complex than necessary). The real, simpler proof:
    // `BackendChoice::Gl` is a backend `Auto` (`Backends::PRIMARY |
    // Backends::GL`) would only ever fall back to, never prefer over
    // Metal on this machine -- so if the explicit choice were
    // silently ignored and treated as Auto, this call would return
    // `Some(Metal)`. `None` (genuinely no GL adapter) or
    // `Some(Gl)` (a GL adapter that really exists) both correctly
    // prove the choice reached `to_wgpu`/`build_instance`; only
    // `Some(Metal)` (or any other backend) would mean it did not.
    // This machine genuinely has no GL adapter (confirmed by
    // actually running this test and reading the real `None` result,
    // not assumed): not because Apple removed OpenGL -- the
    // framework still ships on macOS -- but because wgpu's own GL
    // backend goes through EGL/ANGLE on every platform, and macOS has
    // neither present by default (an earlier version of this comment
    // said "Apple deprecated and removed OpenGL support", which
    // overstated the real cause -- corrected on review). This also
    // means the real `Backends::GL`-only retry inside
    // `create_device_sync` genuinely runs and genuinely fails here
    // too (`choice` is `Gl` already, so the retry is skipped per its
    // own doc -- this call exercises the no-retry-when-already-Gl
    // branch specifically, not the retry path itself).
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn create_device_sync_honors_an_explicit_backend_choice() {
        let result = create_device_sync(BackendChoice::Gl, None::<HeadlessSurfaceCreator>);
        match result {
            None => println!(
                "BackendChoice::Gl genuinely found no adapter on this machine -- correct \
                 discriminating result: Auto would have returned Some(Metal) instead if the \
                 explicit choice had been silently ignored"
            ),
            Some(created) => {
                assert_eq!(
                    created.backend,
                    wgpu::Backend::Gl,
                    "expected BackendChoice::Gl to either find no adapter at all, or a real Gl \
                     one -- Some(Metal) specifically would mean the explicit choice was \
                     silently ignored and treated as Auto instead"
                );
                println!(
                    "BackendChoice::Gl honored: created device on adapter {:?} backend {}",
                    created.adapter_name,
                    backend_name(created.backend)
                );
            }
        }
    }

    #[test]
    fn backend_name_covers_every_plan_named_backend() {
        assert_eq!(backend_name(wgpu::Backend::Metal), "Metal");
        assert_eq!(backend_name(wgpu::Backend::Vulkan), "Vulkan");
        assert_eq!(backend_name(wgpu::Backend::Dx12), "Dx12");
        assert_eq!(backend_name(wgpu::Backend::Gl), "Gl");
        assert_eq!(backend_name(wgpu::Backend::BrowserWebGpu), "BrowserWebGpu");
    }

    #[test]
    fn resolve_present_mode_uses_the_requested_mode_when_supported() {
        let supported = [
            wgpu::PresentMode::Fifo,
            wgpu::PresentMode::Immediate,
            wgpu::PresentMode::FifoRelaxed,
        ];
        assert_eq!(
            resolve_present_mode(wgpu::PresentMode::Immediate, &supported),
            wgpu::PresentMode::Immediate
        );
        assert_eq!(
            resolve_present_mode(wgpu::PresentMode::FifoRelaxed, &supported),
            wgpu::PresentMode::FifoRelaxed
        );
        assert_eq!(
            resolve_present_mode(wgpu::PresentMode::Fifo, &supported),
            wgpu::PresentMode::Fifo
        );
    }

    #[test]
    fn resolve_present_mode_falls_back_to_fifo_when_unsupported() {
        // A real, not hypothetical, case: Fifo is the only mode wgpu
        // guarantees everywhere, so a surface whose own real
        // capabilities list only Fifo is a real condition, not a
        // contrived empty slice.
        let fifo_only = [wgpu::PresentMode::Fifo];
        assert_eq!(
            resolve_present_mode(wgpu::PresentMode::Immediate, &fifo_only),
            wgpu::PresentMode::Fifo,
            "expected an unsupported Immediate request to fall back to Fifo"
        );
        assert_eq!(
            resolve_present_mode(wgpu::PresentMode::FifoRelaxed, &fifo_only),
            wgpu::PresentMode::Fifo,
            "expected an unsupported FifoRelaxed request to fall back to Fifo"
        );
        // Even an empty supported list (degenerate, but not a panic
        // case) must fall back, not index out of bounds or crash.
        assert_eq!(
            resolve_present_mode(wgpu::PresentMode::Fifo, &[]),
            wgpu::PresentMode::Fifo
        );
    }

    #[test]
    fn surface_color_format_is_linear_unless_srgb_is_requested() {
        use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba16Float};
        // Preferred sRGB format, linear twin available: linear by default.
        let caps = [Bgra8UnormSrgb, Bgra8Unorm, Rgba16Float];
        assert_eq!(surface_color_format(&caps, false), Some(Bgra8Unorm));
        assert_eq!(surface_color_format(&caps, true), Some(Bgra8UnormSrgb));
        // Preferred linear format: sRGB twin chosen only on request.
        let caps = [Bgra8Unorm, Bgra8UnormSrgb];
        assert_eq!(surface_color_format(&caps, false), Some(Bgra8Unorm));
        assert_eq!(surface_color_format(&caps, true), Some(Bgra8UnormSrgb));
        // Wanted twin unsupported: keep the preferred format.
        assert_eq!(
            surface_color_format(&[Bgra8UnormSrgb], false),
            Some(Bgra8UnormSrgb)
        );
        assert_eq!(
            surface_color_format(&[Rgba16Float], true),
            Some(Rgba16Float)
        );
        assert_eq!(surface_color_format(&[], false), None);
    }

    // Pins the Rust half of the real C++/Rust FFI contract
    // (`BackendChoice::from_ffi_discriminant`'s own doc: `WgpuDrv.cpp`'s
    // `StaticConstructor` registers a UEnum with members in exactly
    // this order, 0=Auto..4=Gl). This test only exercises the Rust
    // side -- it cannot by itself catch a future reorder of
    // `WgpuDrv.cpp`'s own `Backends->Names` array, which would still
    // pass this test while silently selecting the wrong backend from
    // a correctly-set ini value (an earlier version of this comment
    // overclaimed "either side"; corrected on review). Keep the two
    // orders in sync by hand; no automated cross-language check exists
    // for this. No GPU needed.
    #[test]
    fn from_ffi_discriminant_matches_the_real_ue1_enum_order() {
        assert_eq!(
            BackendChoice::from_ffi_discriminant(0),
            Some(BackendChoice::Auto)
        );
        assert_eq!(
            BackendChoice::from_ffi_discriminant(1),
            Some(BackendChoice::Metal)
        );
        assert_eq!(
            BackendChoice::from_ffi_discriminant(2),
            Some(BackendChoice::Vulkan)
        );
        assert_eq!(
            BackendChoice::from_ffi_discriminant(3),
            Some(BackendChoice::Dx12)
        );
        assert_eq!(
            BackendChoice::from_ffi_discriminant(4),
            Some(BackendChoice::Gl)
        );
        assert_eq!(
            BackendChoice::from_ffi_discriminant(5),
            None,
            "expected an out-of-range discriminant (one past the real UEnum's last member) to \
             return None, not silently wrap to a valid variant"
        );
        assert_eq!(BackendChoice::from_ffi_discriminant(u32::MAX), None);
    }

    // Plan's own V2 verification: "cargo test -p hp2-wgpu validates
    // every .wgsl via naga". No GPU adapter needed -- parsing and
    // validating WGSL is pure CPU-side work naga does without touching
    // any backend, so this runs in CI (ci.yml's runners have no GPU)
    // unlike the two #[ignore]d tests above. Iterates
    // `src/shaders/*.wgsl` by directory listing rather than naming
    // `simple.wgsl` specifically, so a future shader file can't skip
    // validation just by existing without a matching test update; a
    // non-empty-directory assertion guards against an empty glob
    // silently "passing".
    //
    // Capabilities::empty(), not ::default(): checked naga's own
    // source (naga-30.0.1/src/valid/mod.rs's `impl Default for
    // Capabilities`) before relying on either -- `default()` is
    // `MULTISAMPLED_SHADING | CUBE_ARRAY_TEXTURES`, not an
    // empty/no-extensions baseline as an earlier version of this
    // comment wrongly claimed (caught on review). `empty()` is the
    // real conservative choice, and the right one for this plan: it
    // matches baseline WebGPU with no optional capabilities assumed,
    // so a shader that accidentally relies on a native-only capability
    // fails here instead of surfacing later as a Phase 8 web-target
    // regression.
    #[test]
    fn every_wgsl_shader_parses_and_validates() {
        fn validate(label: &str, source: &str) {
            let module = naga::front::wgsl::parse_str(source)
                .unwrap_or_else(|e| panic!("{label} failed to parse: {e}"));
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::default(),
                naga::valid::Capabilities::empty(),
            );
            validator
                .validate(&module)
                .unwrap_or_else(|e| panic!("{label} failed naga validation: {e}"));
        }

        let shader_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/shaders");
        let mut checked = 0usize;
        for entry in std::fs::read_dir(shader_dir)
            .unwrap_or_else(|e| panic!("failed to list {shader_dir}: {e}"))
        {
            let path = entry
                .unwrap_or_else(|e| panic!("failed to list {shader_dir}: {e}"))
                .path();
            if path.extension().and_then(|e| e.to_str()) != Some("wgsl") {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_else(|| panic!("non-UTF-8 shader filename: {}", path.display()));
            if stem == "common" {
                // common.wgsl has no @vertex/@fragment entry points and
                // is never a standalone shader -- validated here on its
                // own (naga accepts a module of only unused helper
                // functions) rather than via shader_source(), which
                // would concatenate it with itself.
                let source = std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
                validate("common.wgsl", &source);
            } else if stem.starts_with("world_post") {
                // Fragments composed by draw::world_post_source (feature consts
                // prepended, the AO helper appended); validated as composed. Every
                // feature combination is covered in world_scale's tests.
                let all = draw::WorldPost { bloom: true, bloom_strength: 100, ambient_occlusion: true, color_grading: true, sharpen: true, fxaa: true };
                validate(&format!("{stem}.wgsl (composed)"), &draw::world_post_source(all, 1));
            } else {
                // Every other shader is validated the same way real
                // pipeline creation will eventually build it --
                // common.wgsl concatenated in front, via the same
                // shader_source() helper, not a second ad hoc
                // concatenation that could drift out of sync with it.
                validate(
                    &format!("{stem}.wgsl (+ common.wgsl)"),
                    &shader_source(stem),
                );
            }
            checked += 1;
        }
        assert!(
            checked > 0,
            "expected at least one .wgsl file under {shader_dir}, found none -- an empty \
             directory must not make this test vacuously pass"
        );
    }

    // Settles, empirically, what the DrawComplex_GLSL.cpp scoping
    // paragraph above said about `textureSample` inside non-uniform
    // control flow (a loop whose exit depends on a per-fragment
    // texture-read value) -- rather than leaving it an unverified
    // expectation, or (worse) restating it as a "fact" without ever
    // actually trying it, which is what happened before this was
    // caught on review. Real, surprising result: naga's validator
    // accepts this. It does not implement (or does not apply here)
    // WGSL's full uniformity-analysis restriction on implicit-
    // derivative texture sampling the way the spec describes it --
    // confirmed by running this exact repro, not assumed from how
    // strict WGSL/Tint's rules are described in general. This means
    // `every_wgsl_shader_parses_and_validates`'s naga-based CI check
    // cannot be relied on to catch a parallax loop ported with plain
    // `textureSample` left in -- a real backend (Metal/Tint, or
    // whatever a web build's WebGPU implementation uses) may still
    // reject it, or worse, silently produce wrong derivatives, but
    // naga validation passing is not evidence either way. The
    // `textureSampleGrad`/`textureSampleLevel` porting note in that
    // scoping paragraph still stands on its own correctness grounds
    // (matching the WGSL spec's own written restriction), just not on
    // "naga will catch it if we get it wrong". Not real shader code
    // from this crate -- a minimal, self-contained repro of the exact
    // shape the parallax loops have, small enough to keep inline
    // rather than as a separate `.wgsl` fixture file.
    #[test]
    fn naga_accepts_texture_sample_in_non_uniform_control_flow() {
        let source = r#"
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;

@fragment
fn f(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    var c = vec4<f32>(0.0);
    var h = 1.0;
    loop {
        if h <= 0.0 {
            break;
        }
        c = textureSample(t, s, uv);
        h -= c.r;
    }
    return c;
}
"#;
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("repro shader failed to parse: {e}"));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::default(),
            naga::valid::Capabilities::empty(),
        );
        let result = validator.validate(&module);
        assert!(
            result.is_ok(),
            "expected naga to accept textureSample inside non-uniform control flow (this test \
             exists to document and pin that real, surprising behavior -- if naga now rejects \
             it, a naga upgrade changed this and every_wgsl_shader_parses_and_validates can \
             newly be relied on to catch it; update the doc paragraph this test references, \
             don't just loosen this assertion): {result:?}"
        );
    }

    // `every_wgsl_shader_parses_and_validates`'s naga Capabilities::empty()
    // check validated `simple.wgsl` even while it still used
    // `var<storage, read>` for its draw-parameters array -- naga
    // capabilities gate *language features* (e.g. a binding-array
    // extension), not per-limit numeric caps like "zero storage
    // buffers", so that check alone cannot catch a limit regression
    // like the one this test exists to catch (caught on review).
    // This creates a real device with `required_limits:
    // wgpu::Limits::downlevel_webgl2_defaults()` -- not the adapter's
    // own limits the way `create_device_sync` does for its normal
    // callers -- and builds the exact same pipeline
    // `simple_wgsl_builds_a_render_pipeline_on_a_real_adapter` does.
    // wgpu validates a created pipeline against the *device's* limits,
    // not the adapter's (confirmed by this test actually running,
    // same Metal backend as every other real-GPU test here -- there is
    // no WebGL2/Gl backend available to run this on in this
    // environment, so this proves the shader survives WebGL2's binding
    // limits on whatever backend is actually present, not that it
    // runs correctly under a real WebGL2/Gl backend, which remains
    // unverified), so a storage binding (or any other
    // downlevel-incompatible requirement) fails pipeline creation here
    // even on a desktop GPU that would otherwise happily support it.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn simple_wgsl_pipeline_builds_under_webgl2_downlevel_limits() {
        let instance = build_instance(BackendChoice::Auto);
        let adapter =
            request_adapter_raw(&instance, None).expect("expected a real GPU adapter to exist");
        let downlevel_limits = wgpu::Limits::downlevel_webgl2_defaults();
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("hp2-wgpu device (WebGL2 downlevel limits)"),
                required_limits: downlevel_limits,
                ..Default::default()
            }))
            .unwrap_or_else(|e| {
                panic!(
                    "expected this adapter to support WebGL2's downlevel limits (it supports \
                     strictly more than a real WebGL2 backend would): {e}"
                )
            });
        // Proves the constraint is actually in force on this device,
        // not merely requested -- wgpu's own docs describe
        // required_limits as a *minimum* the device must support, not
        // a hard ceiling every backend enforces downward, so without
        // this check a backend that silently granted more than asked
        // could make the rest of this test pass for the wrong reason
        // (plenty of real storage buffers available) rather than the
        // one it claims to prove (the shader has none to begin with).
        assert_eq!(
            device.limits().max_storage_buffers_per_shader_stage,
            0,
            "expected the device to actually report zero storage buffers under \
             downlevel_webgl2_defaults -- if this fails, the device granted more than \
             requested and the rest of this test no longer proves what its name claims"
        );
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("simple.wgsl (WebGL2 downlevel limits)"),
            source: wgpu::ShaderSource::Wgsl(shader_source("simple").into()),
        });
        let vertex_attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 12,
                shader_location: 1,
            },
        ];
        let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("simple.wgsl pipeline (WebGL2 downlevel limits)"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attributes,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Bgra8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let internal_err = pollster::block_on(internal_scope.pop());
        let validation_err = pollster::block_on(validation_scope.pop());
        if let Some(err) = validation_err.or(internal_err) {
            panic!(
                "simple.wgsl's pipeline failed to build under WebGL2 downlevel limits -- this \
                 is exactly the bug class the storage-buffer-vs-uniform-array fix exists to \
                 prevent: {err}"
            );
        }
        println!(
            "simple.wgsl's pipeline built successfully under wgpu::Limits::downlevel_webgl2_defaults()"
        );
    }

    // Negative control for the two real-GPU pipeline tests below: proves
    // the push_error_scope/pop_error_scope mechanism they both rely on
    // actually catches a real failure, rather than only ever observing
    // `None` regardless of whether anything went wrong (which an error
    // scope that silently never captures anything would also produce).
    // Deliberately creates a pipeline whose vertex buffer layout
    // declares only one Float32x3 attribute at location 0 while
    // simple.wgsl's vs_main also requires a location-1 `u32` --
    // asserts the resulting pipeline creation reports a real error
    // through the Validation-filtered scope.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn mismatched_vertex_layout_is_caught_by_the_error_scope() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let scope = created
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let module = created
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("simple.wgsl (negative control)"),
                source: wgpu::ShaderSource::Wgsl(shader_source("simple").into()),
            });
        // Only location 0 (coords) -- vs_main's location 1 (draw_id) is
        // left undeclared on purpose.
        let incomplete_attributes = [wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        }];
        let _pipeline = created
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("simple.wgsl pipeline (negative control)"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 12,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &incomplete_attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                // Real fragment stage + color target, identical to the
                // passing pipeline test below -- the *only* difference
                // from that test is the incomplete vertex attributes
                // above, so a caught error here can only be attributed
                // to that mismatch, not (as an earlier draft of this
                // test did, caught by actually reading its real error
                // message instead of trusting `is_some()`) to an
                // unrelated "no render target specified" error from
                // `fragment: None`.
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Bgra8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let err = pollster::block_on(scope.pop());
        let err = err.unwrap_or_else(|| {
            panic!(
                "expected a real validation error for a vertex buffer layout missing the \
                 shader's location-1 input -- if this is None, the error-scope mechanism the \
                 other real-GPU pipeline tests rely on is not actually catching failures"
            )
        });
        let message = format!("{err:?}");
        assert!(
            message.contains("location: 1") && message.contains("Missing"),
            "expected the caught error to specifically mention the missing location-1 \
             input, not some unrelated validation failure -- got: {message}"
        );
        println!("negative control confirmed: error scope caught {err:?}");
    }

    // Stronger than naga validation alone -- and stronger than only
    // calling `create_shader_module`, which an earlier version of this
    // test did and wrongly described as proving a Metal compile
    // (caught on review): reading wgpu-hal's own Metal backend
    // (wgpu-hal-30.0.1/src/metal/device.rs's `create_shader_module`)
    // shows the `ShaderInput::Naga` case -- what `ShaderSource::Wgsl`
    // actually produces -- only wraps the naga IR
    // (`ShaderModuleSource::Naga(naga)`), no MSL text, no
    // `device.newLibraryWithSource_options_error` call (the real
    // Metal shader compiler) at all. That real call only happens for
    // the separate `ShaderInput::Msl` case. The real MSL translation
    // and compiler invocation for a WGSL-sourced module happens later,
    // inside `create_render_pipeline` -- so this test creates a real
    // (if minimal) pipeline, not just a shader module, to actually
    // exercise that path. `layout: None` lets wgpu derive the bind
    // group layout from `simple.wgsl`'s own `@group`/`@binding`
    // declarations instead of this test hand-constructing one that
    // could itself drift out of sync with the shader and mask a real
    // mismatch.
    //
    // Two nested error scopes, not one: a failed MSL translation or
    // Metal compile inside create_render_pipeline could in principle
    // surface as an Internal error rather than a Validation error, and
    // a Validation-only scope would silently miss it -- so this pops
    // both and fails on either.
    //
    // push_error_scope(Validation)/pop_error_scope: wgpu's
    // create_shader_module/create_render_pipeline return their handles
    // unconditionally (not a Result), with any real compile error
    // surfacing later through this out-of-band error-scope mechanism
    // instead -- confirmed by reading their real signatures before
    // relying on this, not assumed from create_device_sync's own
    // device.poll pattern. The negative-control test above proves this
    // mechanism actually catches a real failure rather than only ever
    // observing `None`. Same #[ignore] reasoning as the other
    // real-GPU tests above: needs a real adapter, CI runners have
    // none.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn simple_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let validation_scope = created
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let module = created
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("simple.wgsl"),
                source: wgpu::ShaderSource::Wgsl(shader_source("simple").into()),
            });
        // Matches VertexInput: @location(0) coords: vec3<f32>,
        // @location(1) draw_id: u32.
        let vertex_attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 12, // size_of::<[f32; 3]>()
                shader_location: 1,
            },
        ];
        let _pipeline = created
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("simple.wgsl pipeline"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 16, // 3 * size_of::<f32>() + size_of::<u32>()
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &vertex_attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Bgra8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let internal_err = pollster::block_on(internal_scope.pop());
        let validation_err = pollster::block_on(validation_scope.pop());
        if let Some(err) = validation_err.or(internal_err) {
            panic!(
                "simple.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
                created.adapter_name,
                backend_name(created.backend)
            );
        }
        println!(
            "simple.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised) on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    // Same reasoning as simple_wgsl_builds_a_render_pipeline_on_a_real_adapter
    // (real MSL translation + Metal compiler invocation, not just naga
    // validation) applied to tile.wgsl, which actually exercises a
    // texture/sampler bind group (group 2) that simple.wgsl has no
    // equivalent of -- this is the first test in this crate to prove a
    // texture+sampler binding declared in WGSL, with `layout: None`
    // deriving the group-2 bind group layout from the shader itself,
    // actually survives a real Metal pipeline creation.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn tile_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let validation_scope = created
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let module = created
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("tile.wgsl"),
                source: wgpu::ShaderSource::Wgsl(shader_source("tile").into()),
            });
        // Matches VertexInput: @location(0) coords: vec3<f32>,
        // @location(1) draw_id: u32, @location(2) tex_coords: vec2<f32>.
        let vertex_attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 16,
                shader_location: 2,
            },
        ];
        let _pipeline = created
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tile.wgsl pipeline"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 24, // 3*f32 + u32 + 2*f32 = 12 + 4 + 8
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &vertex_attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Bgra8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let internal_err = pollster::block_on(internal_scope.pop());
        let validation_err = pollster::block_on(validation_scope.pop());
        if let Some(err) = validation_err.or(internal_err) {
            panic!(
                "tile.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
                created.adapter_name,
                backend_name(created.backend)
            );
        }
        println!(
            "tile.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised, including a real texture/sampler bind group) \
             on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    // Same reasoning as the other real-GPU pipeline tests (real MSL
    // translation + Metal compiler invocation, not just naga
    // validation) applied to gouraud.wgsl, which is the first shader
    // in this crate with real per-vertex interpolated (not flat)
    // varyings (light_color/fog_color/tex_coords) alongside the one
    // flat draw_id -- proving a real pipeline with a mix of
    // interpolation modes on the same vertex output survives real
    // Metal pipeline creation.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn gouraud_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let validation_scope = created
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let module = created
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("gouraud.wgsl"),
                source: wgpu::ShaderSource::Wgsl(shader_source("gouraud").into()),
            });
        // Matches VertexInput: @location(0) coords: vec3<f32>,
        // @location(1) draw_id: u32, @location(2) tex_coords: vec2<f32>,
        // @location(3) light_color: vec4<f32>, @location(4) fog_color: vec4<f32>.
        let vertex_attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 16,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 24,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 40,
                shader_location: 4,
            },
        ];
        let _pipeline = created
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("gouraud.wgsl pipeline"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 56, // 12 + 4 + 8 + 16 + 16
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &vertex_attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Bgra8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let internal_err = pollster::block_on(internal_scope.pop());
        let validation_err = pollster::block_on(validation_scope.pop());
        if let Some(err) = validation_err.or(internal_err) {
            panic!(
                "gouraud.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
                created.adapter_name,
                backend_name(created.backend)
            );
        }
        println!(
            "gouraud.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised, including mixed flat/interpolated varyings) \
             on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    // Same reasoning as the other real-GPU pipeline tests applied to
    // complex.wgsl, the fourth and most complex shader in this crate so
    // far: the first test here to prove a pipeline with *three* texture/
    // sampler pairs (diffuse/lightmap/fogmap, all in one bind group)
    // alongside the shared frame uniform and the draw-parameters array.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn complex_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let validation_scope = created
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let module = created
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("complex.wgsl"),
                source: wgpu::ShaderSource::Wgsl(shader_source("complex").into()),
            });
        // Matches VertexInput: @location(0) coords: vec3<f32>,
        // @location(1) draw_id: u32.
        let vertex_attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 12,
                shader_location: 1,
            },
        ];
        let _pipeline = created
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("complex.wgsl pipeline"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 16, // 3*f32 + u32
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &vertex_attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Bgra8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let internal_err = pollster::block_on(internal_scope.pop());
        let validation_err = pollster::block_on(validation_scope.pop());
        if let Some(err) = validation_err.or(internal_err) {
            panic!(
                "complex.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
                created.adapter_name,
                backend_name(created.backend)
            );
        }
        println!(
            "complex.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised, including three texture/sampler pairs in one \
             bind group) on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    // Same reasoning as the other real-GPU pipeline tests, applied to
    // postprocess.wgsl -- the first and only pipeline test in this
    // crate with zero vertex buffers: the real shader (and this port of
    // it) derives everything from @builtin(vertex_index) alone, a
    // well-established fullscreen-triangle-strip idiom, so `vertex.
    // buffers` is an empty slice here, not a placeholder.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn postprocess_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let validation_scope = created
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let module = created
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("postprocess.wgsl"),
                source: wgpu::ShaderSource::Wgsl(shader_source("postprocess").into()),
            });
        let _pipeline = created
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("postprocess.wgsl pipeline"),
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
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Bgra8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let internal_err = pollster::block_on(internal_scope.pop());
        let validation_err = pollster::block_on(validation_scope.pop());
        if let Some(err) = validation_err.or(internal_err) {
            panic!(
                "postprocess.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
                created.adapter_name,
                backend_name(created.backend)
            );
        }
        println!(
            "postprocess.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised, zero vertex buffers) on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    // Proves the UV-flip fix empirically, not just reasoned from the
    // WebGPU spec (the other postprocess.wgsl test only proves the
    // pipeline compiles, not that it samples the right texel). Uploads
    // a real 2x2 source texture, red on top row (y=0 in upload order,
    // which is WebGPU's top-left texel per the spec facts documented in
    // postprocess.wgsl's own header), blue on bottom row; renders
    // through the real postprocess pipeline into a 2x2 render target
    // with gamma=1/y_scale=1 (so GammaCorrect and the YScale multiply
    // are both no-ops, isolating the UV computation as the only thing
    // under test); reads the render target back and asserts its own
    // top row is red -- if the UV flip were wrong (the literal GLSL
    // formula), the top row would read back blue instead. Also doubles
    // as this crate's first real render-to-texture + readback path,
    // the same mechanism frame capture and editor hit-testing will
    // need later.
    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn postprocess_wgsl_samples_the_top_row_at_ndc_y_plus_one() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let device = &created.device;
        let queue = &created.queue;

        // 2x2 RGBA8 source texture: row 0 (first in upload order, i.e.
        // WebGPU's top texel row) is red, row 1 is blue.
        let source_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("uv flip test source"),
            size: wgpu::Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        #[rustfmt::skip]
        let source_pixels: [u8; 16] = [
            255, 0, 0, 255,   255, 0, 0, 255, // row 0: red, red
            0, 0, 255, 255,   0, 0, 255, 255, // row 1: blue, blue
        ];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &source_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &source_pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(2),
            },
            wgpu::Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
        );
        let source_view = source_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let source_sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());

        // frame: FrameUniforms -- only gamma (byte offset 512) and
        // y_scale (byte offset 524) matter to postprocess.wgsl; both
        // set to 1.0 (a no-op gamma correct, no vertical flip from
        // YScale) so the UV computation is the only thing under test.
        // 8 mat4x4<f32> (64 bytes each) + 4 f32 = 528 bytes total,
        // matching common.wgsl's real FrameUniforms layout.
        let mut frame_bytes = [0u8; 528];
        frame_bytes[512..516].copy_from_slice(&1.0f32.to_le_bytes()); // gamma
        frame_bytes[524..528].copy_from_slice(&1.0f32.to_le_bytes()); // y_scale
        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uv flip test frame uniforms"),
            size: 528,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&frame_buffer, 0, &frame_bytes);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("postprocess.wgsl"),
            source: wgpu::ShaderSource::Wgsl(shader_source("postprocess").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("uv flip test pipeline"),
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
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uv flip test frame bind group"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buffer.as_entire_binding(),
            }],
        });
        let source_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uv flip test source bind group"),
            layout: &pipeline.get_bind_group_layout(1),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&source_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&source_sampler),
                },
            ],
        });

        let render_target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("uv flip test render target"),
            size: wgpu::Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let render_target_view = render_target.create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("uv flip test render pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &render_target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &frame_bind_group, &[]);
            pass.set_bind_group(1, &source_bind_group, &[]);
            pass.draw(0..4, 0..1);
        }

        // Readback buffer: copy_texture_to_buffer requires bytes_per_row
        // to be a multiple of 256 (unlike write_texture), so this pads
        // each 8-byte real row out to 256 bytes.
        let padded_bytes_per_row = 256u32;
        let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uv flip test readback buffer"),
            size: (padded_bytes_per_row as u64) * 2,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(2),
                },
            },
            wgpu::Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(std::iter::once(encoder.finish()));

        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");
        let top_row_red_pixel = &mapped[0..4];
        assert_eq!(
            top_row_red_pixel,
            &[255u8, 0, 0, 255],
            "expected the render target's top row to read back red (sampling the source \
             texture's top row at NDC y=+1) -- if this reads blue instead, the UV flip fix \
             regressed back to the literal GLSL formula; got {top_row_red_pixel:?}"
        );
        // Row 1 starts at the padded offset 256 (padded_bytes_per_row
        // above), not immediately after the 4-byte top-left pixel --
        // checking only the top row would let a degenerate result pass
        // (e.g. a UV that is constant 0 everywhere would sample red for
        // every pixel, top and bottom, and still pass the assertion
        // above); checking that the bottom row is genuinely blue is
        // what actually proves the orientation, not just "some pixel
        // somewhere is red".
        let bottom_row_blue_pixel = &mapped[256..260];
        assert_eq!(
            bottom_row_blue_pixel,
            &[0u8, 0, 255, 255],
            "expected the render target's bottom row to read back blue (sampling the source \
             texture's bottom row at NDC y=-1) -- got {bottom_row_blue_pixel:?}"
        );
        println!(
            "postprocess.wgsl's UV flip confirmed empirically: top row of the render target \
             sampled red, bottom row sampled blue, matching the source texture's real \
             orientation, not a degenerate constant UV, on adapter {:?} backend {}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn capture_presented_frame_writes_the_rendered_frame_and_meta() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let dir = std::env::temp_dir().join(format!("hp2-capture-lib-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("expected a writable temp directory");
        let mut loop_state = RenderLoop::new();
        loop_state.capture = Some(capture::FrameCapture::new(
            dir.clone(),
            "Entry".to_string(),
            Some(30),
        ));
        loop_state.set_backing_scale(2.0);
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("capture_presented_frame test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );
        loop_state.upload_texture(
            &created,
            99,
            1,
            1,
            &[255, 255, 255, 255],
            crate::texture::TextureOptions::default(),
        );
        // Left half of the 64px target: green over the blue clear.
        loop_state.queue_tile(TileDrawRequest {
            cache_id: 99,
            x: 0.0,
            y: 49.5,
            xl: 50.0,
            yl: 1.0,
            u: 0.0,
            v: 0.0,
            ul: 1.0,
            vl: 1.0,
            z: 1.0,
            color: [0.0, 1.0, 0.0, 1.0],
            poly_flags: 0,
            u_scale: 1.0,
            v_scale: 1.0,
            texture_alpha: None,
            fx2: 50.0,
            fy2: 50.0,
        });
        let did_unlock = unlock_frame(&created, &mut loop_state, false);
        assert!(
            did_unlock,
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        capture_presented_frame(&created, &mut loop_state, &render_target);

        let mut reader = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(dir.join("frame_000000.png"))
                .expect("expected frame_000000.png to be written"),
        ))
        .read_info()
        .expect("expected a readable PNG header");
        assert_eq!(reader.info().color_type, png::ColorType::Rgb);
        assert_eq!((reader.info().width, reader.info().height), (64, 1));
        let mut buffer = vec![
            0;
            reader
                .output_buffer_size()
                .expect("expected a PNG buffer size")
        ];
        reader
            .next_frame(&mut buffer)
            .expect("expected the PNG pixel data to decode");
        assert_eq!(
            &buffer[8 * 3..8 * 3 + 3],
            &[0u8, 255, 0],
            "expected green at pixel 8"
        );
        assert_eq!(
            &buffer[56 * 3..56 * 3 + 3],
            &[0u8, 0, 255],
            "expected the blue clear at pixel 56"
        );
        let meta = std::fs::read_to_string(dir.join("frame_meta.json"))
            .expect("expected frame_meta.json to be written");
        assert_eq!(
            meta,
            format!(
                "{{\"captures\":[{{\"width_px\":64,\"height_px\":1,\"backing_scale_factor\":2.000000,\"renderer\":\"{}\",\"ticks\":30,\"map\":\"Entry\"}}]}}\n",
                created.adapter_name
            )
        );
        std::fs::remove_dir_all(&dir).expect("expected the temp capture dir to be removable");
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn capture_presented_frame_disables_capture_when_texture_lacks_copy_src() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let dir = std::env::temp_dir().join(format!(
            "hp2-capture-lib-test-{}-nocopy",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("expected a writable temp directory");
        let mut loop_state = RenderLoop::new();
        loop_state.capture = Some(capture::FrameCapture::new(dir.clone(), String::new(), None));
        let texture = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("capture_presented_frame no COPY_SRC test texture"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        capture_presented_frame(&created, &mut loop_state, &texture);

        assert!(
            loop_state.capture.is_none(),
            "expected capture to be disabled when the presented texture lacks COPY_SRC"
        );
        assert!(
            !dir.join("frame_000000.png").exists(),
            "expected no frame to be written when capture is disabled"
        );
        std::fs::remove_dir_all(&dir).expect("expected the temp capture dir to be removable");
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly"]
    fn capture_only_frame_initializes_png_capture_without_a_surface() {
        const CHILD: &str = "HP2_CAPTURE_ONLY_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
                .expect("expected a real device");
            let mut renderer = RenderLoop::new();
            assert_eq!(
                lock_capture_only_frame_rgba(&created, &mut renderer, 4, 2, [1.0, 0.0, 0.0, 1.0]),
                FrameOutcome::CaptureOnly,
            );
            assert!(unlock_frame(&created, &mut renderer, true));
            assert_eq!(renderer.counts().presented, 0);
            assert_eq!(renderer.counts().occluded, 1);
            return;
        }
        // Environment configuration belongs to a child, not parallel libtests.
        let directory = std::env::var_os("HP2_ARTIFACT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!(
                "headless-capture-{}-{}",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
            ));
        std::fs::create_dir_all(&directory).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::capture_only_frame_initializes_png_capture_without_a_surface", "--ignored", "--nocapture"])
            .env(CHILD, "1")
            .env("HP2_CAPTURE_FRAMES", &directory)
            .env_remove("HP2_CAPTURE_FRAME_INDICES")
            .output()
            .expect("launching isolated capture test");
        assert!(
            output.status.success(),
            "capture child failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        let mut reader = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(directory.join("frame_000000.png")).expect("headless frame capture"),
        )).read_info().unwrap();
        assert_eq!((reader.info().width, reader.info().height), (4, 2));
        assert_eq!(reader.info().color_type, png::ColorType::Rgb);
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut pixels).unwrap();
        for pixel in pixels[..frame.buffer_size()].as_chunks::<3>().0 {
            assert_eq!(*pixel, [255, 0, 0]);
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn capture_only_frame_is_captured_but_never_presented() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let dir = std::env::temp_dir().join(format!(
            "hp2_capture_only_frame_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should be after the Unix epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("expected a writable temp directory");
        let mut loop_state = RenderLoop::new();
        loop_state.capture = Some(capture::FrameCapture::new(
            dir.clone(),
            "Entry".into(),
            None,
        ));
        loop_state.set_backing_scale(2.0);

        // Bgra8Unorm: the real macOS swapchain format family, so the
        // capture's BGRA->RGBA swap is exercised too.
        begin_capture_only_frame(
            &created,
            &mut loop_state,
            4,
            2,
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::Color::RED,
        );
        assert!(unlock_frame(&created, &mut loop_state, true));
        let first_target = loop_state
            .capture_target
            .clone()
            .expect("expected the capture target to be kept for reuse");
        // Blit=0: no capture point, same as a surface frame.
        begin_capture_only_frame(
            &created,
            &mut loop_state,
            4,
            2,
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::Color::RED,
        );
        assert!(unlock_frame(&created, &mut loop_state, false));
        assert_eq!(
            loop_state.capture_target.as_ref(),
            Some(&first_target),
            "expected a same-shape capture-only frame to reuse its target"
        );

        assert_eq!(
            loop_state.counts.presented, 0,
            "a capture-only frame is never presented"
        );
        assert!(
            !dir.join("frame_000001.png").exists(),
            "Blit=0 must not capture"
        );
        let mut reader = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(dir.join("frame_000000.png"))
                .expect("expected frame_000000.png to be written"),
        ))
        .read_info()
        .expect("expected a valid PNG header");
        assert_eq!((reader.info().width, reader.info().height), (4, 2));
        let mut buffer = vec![0; reader.output_buffer_size().expect("expected a frame size")];
        reader
            .next_frame(&mut buffer)
            .expect("expected the PNG pixel data to decode");
        assert_eq!(
            buffer,
            [255, 0, 0].repeat(8),
            "expected the red clear color, RGB order"
        );
        let meta = std::fs::read_to_string(dir.join("frame_meta.json"))
            .expect("expected frame_meta.json to be written");
        assert_eq!(
            meta,
            format!(
                "{{\"captures\":[{{\"width_px\":4,\"height_px\":2,\"backing_scale_factor\":2.000000,\"renderer\":\"{}\",\"ticks\":null,\"map\":\"Entry\"}}]}}\n",
                created.adapter_name
            )
        );
        std::fs::remove_dir_all(&dir).expect("expected the temp capture dir to be removable");
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn tile_uvs_past_the_texture_edge_repeat_instead_of_clamping() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop tile repeat test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        created.queue.write_buffer(
            loop_state
                .frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1)
                .unwrap(),
            256,
            &identity_diagonal,
        );
        // 2x1 texture: texel 0 red, texel 1 blue. Nearest filtering, Repeat on U.
        loop_state.upload_texture(
            &created,
            99,
            2,
            1,
            &[255, 0, 0, 255, 0, 0, 255, 255],
            crate::texture::TextureOptions {
                srgb: false,
                sampler_key: crate::texture::SamplerKey {
                    clamp_u: false,
                    clamp_v: false,
                    no_smooth: true,
                },
            },
        );
        // fx2=50 maps x in 0..100 onto NDC -1..1, so xl=100 covers the whole
        // 64px target. u_mult = 1 / (u_scale * 2) = 0.5, so ul=4.0 samples
        // texture U 0..2 across the tile: two repeats. A clamped sampler
        // would show blue at columns 36 and 52; a repeating one shows red
        // at 36 and blue at 52.
        loop_state.queue_tile(TileDrawRequest {
            cache_id: 99,
            x: 0.0,
            y: 49.5,
            xl: 100.0,
            yl: 1.0,
            u: 0.0,
            v: 0.0,
            ul: 4.0,
            vl: 1.0,
            z: 1.0,
            color: [1.0, 1.0, 1.0, 1.0],
            poly_flags: 0,
            u_scale: 1.0,
            v_scale: 1.0,
            texture_alpha: None,
            fx2: 50.0,
            fy2: 50.0,
        });
        let did_unlock = unlock_frame(&created, &mut loop_state, false);
        assert!(
            did_unlock,
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after the real unlock_frame submit");

        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render_loop tile repeat test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_loop tile repeat test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &render_target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");
        let row = &mapped[..256];
        let pixel = |column: usize| &row[column * 4..column * 4 + 4];
        assert_eq!(
            pixel(4),
            &[255u8, 0, 0, 255],
            "expected texel 0 (red) at column 4, full row {row:?}"
        );
        assert_eq!(
            pixel(20),
            &[0u8, 0, 255, 255],
            "expected texel 1 (blue) at column 20, full row {row:?}"
        );
        assert_eq!(
            pixel(36),
            &[255u8, 0, 0, 255],
            "expected U to repeat: red at column 36, full row {row:?}"
        );
        assert_eq!(
            pixel(52),
            &[0u8, 0, 255, 255],
            "expected U to repeat: blue at column 52, full row {row:?}"
        );
    }

    /// Creates the 64x1 `Rgba8Unorm` target the tile blend/depth tests draw into.
    fn new_64px_target(created: &CreatedDevice) -> wgpu::Texture {
        created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_loop tile blend/depth test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    /// `begin_offscreen_frame` plus the reference scene and an identity
    /// modelviewproj (frame uniforms offset 256), so a tile's `(x, y, z)`
    /// reaches clip space unchanged and its depth is `z`.
    fn begin_identity_frame(
        created: &CreatedDevice,
        loop_state: &mut RenderLoop,
        target: &wgpu::Texture,
        clear_color: wgpu::Color,
    ) {
        begin_offscreen_frame(created, loop_state, target, clear_color);
        loop_state.set_scene_node(
            &created.device,
            &created.queue,
            &reference_perspective_scene(),
        );
        let mut identity_diagonal = [0u8; 64];
        for i in 0..4 {
            identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        // Queued draws use the newest segment, which is the one set_scene_node
        // just pushed. With a frame-start seed that is not index 0.
        let segment = loop_state.frame_uniforms_segment_count() - 1;
        created.queue.write_buffer(
            loop_state.frame_uniforms_segment(segment).unwrap(),
            256,
            &identity_diagonal,
        );
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn draw_arena_texture_overwrite_preserves_encoded_and_unrelated_pending_draws() {
        let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("real GPU adapter");
        let options = texture::TextureOptions::default();
        for encode_first in [false, true] {
            let mut renderer = RenderLoop::new();
            let target = new_64px_target(&gpu);
            begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
            renderer.upload_texture(&gpu, 1, 1, 1, &[255, 0, 0, 255], options);
            renderer.upload_texture(&gpu, 2, 1, 1, &[0, 255, 0, 255], options);
            let mut left = full_row_tile(1, 1.0, 0);
            left.xl = 50.0;
            renderer.queue_tile(left);
            if encode_first {
                renderer.clear_z(&gpu);
                assert!(renderer.batches.is_empty());
            }
            // Updating a different resource must not force a submission.
            renderer.upload_texture(&gpu, 2, 1, 1, &[0, 0, 255, 255], options);
            if encode_first {
                assert!(renderer.encoded_texture_reads.contains_key(&1));
            } else {
                assert!(!renderer.batches.is_empty());
            }
            // The earlier red reader, whether pending or encoded, must submit
            // before the same texture's blue queue write.
            renderer.upload_texture(&gpu, 1, 1, 1, &[0, 0, 255, 255], options);
            assert!(renderer.batches.is_empty());
            assert!(renderer.encoded_texture_reads.is_empty());
            let mut right = full_row_tile(1, 1.0, 0);
            right.x = 50.0;
            right.xl = 50.0;
            renderer.queue_tile(right);
            assert!(unlock_frame(&gpu, &mut renderer, false));
            let row = read_64px_row(&gpu, &target);
            assert_eq!(&row[16 * 4..16 * 4 + 4], &[255, 0, 0, 255], "encoded={encode_first}");
            assert_eq!(&row[48 * 4..48 * 4 + 4], &[0, 0, 255, 255], "encoded={encode_first}");
        }
    }

    /// Tile over the whole 64-column row (`fx2=50`, `xl=100`, `y=49.5`,
    /// `yl=1`), sampling texel (0,0) of `cache_id`. Its coverage scales with `z`,
    /// so 0.5 covers the middle 32 columns, including column 32.
    fn full_row_tile(cache_id: u64, z: f32, poly_flags: u32) -> TileDrawRequest {
        TileDrawRequest {
            cache_id,
            x: 0.0,
            y: 49.5,
            xl: 100.0,
            yl: 1.0,
            u: 0.0,
            v: 0.0,
            ul: 1.0,
            vl: 1.0,
            z,
            color: [1.0, 1.0, 1.0, 1.0],
            poly_flags,
            u_scale: 1.0,
            v_scale: 1.0,
            texture_alpha: None,
            fx2: 50.0,
            fy2: 50.0,
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a Metal GPU adapter"]
    fn world_scale_vsync_real_metal_surface_transaction() {
        use std::ffi::c_void;
        #[link(name = "QuartzCore", kind = "framework")]
        unsafe extern "C" {}
        #[link(name = "objc")]
        unsafe extern "C" {
            fn objc_getClass(name: *const i8) -> *mut c_void;
            fn sel_registerName(name: *const i8) -> *mut c_void;
            fn objc_msgSend();
        }
        // A detached layer provides a real Metal surface without opening or
        // presenting a window on the display used by the running UI test.
        unsafe {
            let send: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void = std::mem::transmute(objc_msgSend as *const ());
            let class = objc_getClass(c"CAMetalLayer".as_ptr());
            assert!(!class.is_null());
            let allocated = send(class, sel_registerName(c"alloc".as_ptr()));
            let layer = send(allocated, sel_registerName(c"init".as_ptr()));
            assert!(!layer.is_null());
            let make_surface = |instance: &wgpu::Instance| instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer));
            let gpu = try_create_device_once(BackendChoice::Metal, Some(&make_surface)).expect("Metal surface and adapter");
            let caps = gpu.surface.as_ref().unwrap().get_capabilities(&gpu.adapter);
            if let Some(dir) = std::env::var_os("HP2_ARTIFACT_DIR") {
                std::fs::write(std::path::PathBuf::from(dir).join("metal-present-modes.txt"), format!("{:?}\n", caps.present_modes)).unwrap();
            }
            let mut renderer = RenderLoop::new();
            configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, 1).unwrap();
            assert_eq!(renderer.vsync_mode_live(), Some(1));
            if caps.present_modes.contains(&wgpu::PresentMode::Immediate) {
                configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, 0).unwrap();
                assert_eq!(renderer.vsync_mode_live(), Some(0));
                configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, 1).unwrap();
            }
            if !caps.present_modes.contains(&wgpu::PresentMode::FifoRelaxed) {
                assert!(configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, 2).is_err());
                assert_eq!(renderer.vsync_mode_live(), Some(1));
            }
            let sync_enabled: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i8 = std::mem::transmute(objc_msgSend as *const ());
            let sync_selector = sel_registerName(c"displaySyncEnabled".as_ptr());
            assert_ne!(sync_enabled(layer, sync_selector), 0);
            for (setting, mode) in [(0, wgpu::PresentMode::Immediate), (2, wgpu::PresentMode::FifoRelaxed)] {
                let result = renderer.set_vsync_mode_live(&gpu, setting);
                if caps.present_modes.contains(&mode) {
                    result.unwrap();
                    assert_eq!(renderer.vsync_mode_live(), Some(setting));
                    if setting == 0 { assert_eq!(sync_enabled(layer, sync_selector), 0); }
                    renderer.set_vsync_mode_live(&gpu, 1).unwrap();
                    assert_eq!(renderer.vsync_mode_live(), Some(1));
                    assert_ne!(sync_enabled(layer, sync_selector), 0);
                } else {
                    assert!(result.is_err());
                    assert_eq!(renderer.vsync_mode_live(), Some(1));
                }
            }
            assert!(renderer.set_vsync_mode_live(&gpu, 3).is_err());
            assert_eq!(renderer.vsync_mode_live(), Some(1));
            let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("VSync frame boundary test"),
                size: wgpu::Extent3d { width: 8, height: 8, depth_or_array_layers: 1 },
                mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[],
            });
            begin_offscreen_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
            assert!(renderer.set_vsync_live(&gpu, false).is_err());
            assert_eq!(renderer.vsync_mode_live(), Some(1));
            unlock_frame(&gpu, &mut renderer, false);
            drop(renderer);
            drop(gpu);
            // Recreate both renderer and GPU device, then reapply the saved
            // mode before acquiring the replacement surface's first frame.
            let gpu = try_create_device_once(BackendChoice::Metal, Some(&make_surface)).expect("replacement Metal surface and adapter");
            let mut renderer = RenderLoop::new();
            let saved = if caps.present_modes.contains(&wgpu::PresentMode::Immediate) { 0 } else { 1 };
            configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, saved).unwrap();
            assert_eq!(renderer.vsync_mode_live(), Some(saved));
            assert_eq!(sync_enabled(layer, sync_selector) != 0, saved == 1);
            drop(renderer);
            drop(gpu);
            let release: unsafe extern "C" fn(*mut c_void, *mut c_void) = std::mem::transmute(objc_msgSend as *const ());
            release(layer, sel_registerName(c"release".as_ptr()));
        }
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn world_scale_and_msaa_availability_are_independent_across_scopes() {
        let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("multi scope availability"), size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
        });
        let mut renderer = RenderLoop::new();
        begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
        renderer.upload_texture(&gpu, 1, 1, 1, &[255, 0, 0, 255], texture::TextureOptions::default());
        renderer.set_msaa(&gpu, 4).unwrap();
        assert!(renderer.begin_scaled_world(&gpu).unwrap());
        renderer.queue_tile(full_row_tile(1, 0.5, 0));
        renderer.end_scaled_world(&gpu).unwrap();
        assert!(!renderer.begin_scaled_world(&gpu).unwrap());
        assert!(!renderer.msaa_observed(), "availability publishes only at frame completion");
        unlock_frame(&gpu, &mut renderer, false);
        assert!(renderer.msaa_unavailable());
        assert!(!renderer.world_scale_unavailable(), "100% scale is not unavailable when only MSAA is blocked");
        begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
        renderer.set_msaa(&gpu, 0).unwrap();
        renderer.set_world_scale(&gpu, 50).unwrap();
        assert!(renderer.begin_scaled_world(&gpu).unwrap());
        renderer.queue_tile(full_row_tile(1, 0.5, 0));
        renderer.end_scaled_world(&gpu).unwrap();
        assert!(!renderer.begin_scaled_world(&gpu).unwrap());
        unlock_frame(&gpu, &mut renderer, false);
        assert!(renderer.world_scale_unavailable());
        assert!(!renderer.msaa_unavailable());
        begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
        assert!(renderer.begin_scaled_world(&gpu).unwrap());
        renderer.end_scaled_world(&gpu).unwrap();
        unlock_frame(&gpu, &mut renderer, false);
        assert!(!renderer.world_scale_unavailable(), "a clean next frame clears the prior fallback");
        begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
        unlock_frame(&gpu, &mut renderer, false);
        assert!(!renderer.msaa_observed(), "a completed frame without world scopes is unobserved");
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn world_scale_unsupported_scene_falls_back_without_crashing() {
        let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
        let mut renderer = RenderLoop::new();
        let initial = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sampleable world"), size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[],
        });
        begin_identity_frame(&gpu, &mut renderer, &initial, wgpu::Color::BLACK);
        renderer.set_world_scale(&gpu, 50).unwrap();
        unlock_frame(&gpu, &mut renderer, false);
        let target = new_64px_target(&gpu); // no TEXTURE_BINDING usage
        begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
        assert!(!renderer.begin_scaled_world(&gpu).unwrap());
        unlock_frame(&gpu, &mut renderer, false);
        assert!(renderer.world_scale_unavailable());
        assert!(!renderer.msaa_unavailable());
        assert_eq!(renderer.world_scale(), 50);
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn world_scale_live_graphics_sampler_transaction() {
        let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
        let mut renderer = RenderLoop::new();
        assert_eq!(renderer.anisotropy_live(), 0);
        assert!(renderer.set_anisotropy_live(&gpu, 3).is_err());
        assert_eq!(renderer.anisotropy_live(), 0);
        assert!(renderer.set_vsync_live(&gpu, true).is_err()); // headless
        if gpu.adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING) {
            renderer.set_anisotropy_live(&gpu, 4).unwrap();
            assert_eq!(renderer.anisotropy_live(), 4);
            assert_eq!(renderer.samplers.len(), 8);
            assert!(renderer.set_anisotropy_live(&gpu, 3).is_err());
            assert_eq!(renderer.anisotropy_live(), 4);
            assert_eq!(renderer.samplers.len(), 8);
            renderer.set_anisotropy_live(&gpu, 0).unwrap();
            assert_eq!(renderer.anisotropy_live(), 0);
            assert_eq!(renderer.samplers.len(), 8);
        } else {
            assert!(renderer.set_anisotropy_live(&gpu, 4).is_err());
            assert_eq!(renderer.anisotropy_live(), 0);
        }
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn world_scale_msaa_scope_draws_resolves_and_restores_ui() {
        let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
        let mut renderer = RenderLoop::new();
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("MSAA world scope test"),
            size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
        renderer.upload_texture(&gpu, 1, 1, 1, &[255, 0, 0, 255], texture::TextureOptions::default());
        renderer.upload_texture(&gpu, 2, 1, 1, &[0, 255, 0, 255], texture::TextureOptions::default());
        renderer.set_msaa(&gpu, 4).unwrap();
        assert!(renderer.set_msaa(&gpu, 3).is_err());
        assert_eq!(renderer.msaa(), 4);
        assert!(!renderer.msaa_observed());
        match renderer.set_msaa(&gpu, 2) {
            Ok(()) => { assert_eq!(renderer.msaa(), 2); renderer.set_msaa(&gpu, 4).unwrap(); }
            Err(_) => assert_eq!(renderer.msaa(), 4),
        }
        assert!(renderer.begin_scaled_world(&gpu).unwrap());
        assert!(!renderer.msaa_observed());
        assert_eq!(renderer.depth_target.as_ref().unwrap().0.sample_count(), 4);
        assert!(renderer.set_msaa(&gpu, 0).is_err());
        assert_eq!(renderer.msaa(), 4);
        renderer.end_scaled_world(&gpu).unwrap();
        renderer.set_world_scale(&gpu, 50).unwrap();
        assert!(renderer.begin_scaled_world(&gpu).unwrap());
        assert_eq!(renderer.in_progress.as_ref().unwrap().samples, 4);
        let mut world = full_row_tile(1, 0.5, 0);
        world.y = 0.0;
        world.yl = 100.0;
        renderer.queue_tile(world);
        renderer.end_scaled_world(&gpu).unwrap();
        assert_eq!(renderer.in_progress.as_ref().unwrap().samples, 1);
        renderer.set_msaa(&gpu, 0).unwrap();
        assert_eq!(renderer.msaa(), 0);
        renderer.set_msaa(&gpu, 4).unwrap();
        assert_eq!(renderer.msaa(), 4);
        assert!(!renderer.msaa_observed());
        renderer.clear_z(&gpu);
        let mut ui = full_row_tile(2, 0.5, 0);
        ui.y = 0.0;
        ui.yl = 100.0;
        ui.xl = 30.0;
        renderer.queue_tile(ui);
        assert!(!renderer.begin_scaled_world(&gpu).unwrap());
        assert!(!renderer.msaa_observed());
        unlock_frame(&gpu, &mut renderer, false);
        assert!(renderer.msaa_observed());
        assert!(renderer.msaa_unavailable());
        let row = read_64px_row(&gpu, &target);
        // The world tile covers only half of this one-pixel-high target.
        // A multisample resolve therefore produces partial red coverage.
        assert!(row.as_chunks::<4>().0.iter().any(|p| p[0] > 0 && p[0] < 255 && p[1] == 0), "row: {row:?}");
        assert!(row.as_chunks::<4>().0.contains(&[0, 255, 0, 255]), "row: {row:?}");
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn world_scale_preserves_prior_ui_and_order_across_flushes() {
        let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
        let render = |scale, flush_prior, world_flags| {
            let mut renderer = RenderLoop::new();
            let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("prior UI world-scale target"), size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
            });
            begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
            for (id, rgba) in [(1, [200, 100, 50, 255]), (2, [80, 160, 220, 128]), (3, [0, 255, 0, 255])] {
                renderer.upload_texture(&gpu, id, 1, 1, &rgba, texture::TextureOptions::default());
            }
            renderer.set_world_scale(&gpu, scale).unwrap();
            renderer.queue_tile(full_row_tile(1, 0.5, 0));
            if flush_prior { renderer.clear_z(&gpu); }
            let scaled = renderer.begin_scaled_world(&gpu).unwrap();
            assert!(!scaled, "prior UI requires a full-resolution fallback");
            let stats = renderer.world_scale_observations();
            assert_eq!((stats.scopes, stats.prior_color, stats.scaled), (1, 1, 0));
            assert_eq!(stats.unavailable, u64::from(scale < 100));
            assert!(!renderer.world_scale_unavailable()); // publish only at frame completion
            renderer.clear_z(&gpu);
            renderer.queue_tile(full_row_tile(2, 0.5, world_flags));
            renderer.end_scaled_world(&gpu).unwrap();
            renderer.clear_z(&gpu);
            let mut ui = full_row_tile(3, 0.5, 0);
            ui.xl = 30.0;
            renderer.queue_tile(ui);
            unlock_frame(&gpu, &mut renderer, false);
            assert_eq!(renderer.world_scale_unavailable(), scale < 100);
            read_64px_row(&gpu, &target)
        };
        // Opaque occlusion, modulation, and source-alpha blending.
        for flags in [0, 0x0000_0040, 0x1000_0004] {
            for flushed in [false, true] {
                let reference = render(100, flushed, flags);
                assert_eq!(render(50, flushed, flags), reference);
                assert!(reference.as_chunks::<4>().0.contains(&[0, 255, 0, 255]));
                assert!(reference.as_chunks::<4>().0.iter().any(|pixel| pixel[0] != 0 && pixel[0] != 200));
            }
        }
    }

    /// Copies the 64x1 target's row back to the CPU (256 bytes, RGBA8).
    fn read_64px_row(created: &CreatedDevice, target: &wgpu::Texture) -> Vec<u8> {
        let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render_loop tile blend/depth test readback buffer"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut readback_encoder =
            created
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render_loop tile blend/depth test readback encoder"),
                });
        readback_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        created
            .queue
            .submit(std::iter::once(readback_encoder.finish()));
        let slice = readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| {
            result.expect("readback buffer map_async should succeed on a working device");
        });
        created
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed on a working device");
        let mapped = slice
            .get_mapped_range()
            .expect("buffer should be mapped after a successful map_async + device.poll");
        mapped[..256].to_vec()
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn translucent_tile_blends_one_one_minus_src_color() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        begin_identity_frame(
            &created,
            &mut loop_state,
            &target,
            wgpu::Color {
                r: 0.0,
                g: 0.0,
                b: 0.5,
                a: 1.0,
            },
        );
        loop_state.upload_texture(
            &created,
            301,
            1,
            1,
            &[128, 0, 0, 255],
            crate::texture::TextureOptions::default(),
        );
        // PF_Translucent (0x4) -> DF_TRANSLUCENT; no alpha test, so the
        // fragment is texel * draw_color = (128/255, 0, 0, 1). SetBlend's
        // translucent case is ONE, ONE_MINUS_SRC_COLOR, per channel:
        //   R: 0.502 * 1 + dst.r * (1 - 0.502), dst.r = 0    -> 128
        //   G: 0 * 1 + dst.g * 1, dst.g = 0                  -> 0
        //   B: 0 * 1 + dst.b * (1 - 0), dst.b = 0.5 (clear)  -> 128
        //   A: 1 * 1 + dst.a * (1 - 1), dst.a = 1            -> 255
        loop_state.queue_tile(full_row_tile(301, 1.0, 0x4));
        assert!(
            unlock_frame(&created, &mut loop_state, false),
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        let row = read_64px_row(&created, &target);
        let pixel = &row[32 * 4..32 * 4 + 4];
        println!("translucent tile pixel 32 = {pixel:?}");
        for (channel, (got, want)) in pixel.iter().copied().zip([128u8, 0, 128, 255]).enumerate() {
            assert!(
                got.abs_diff(want) <= 2,
                "channel {channel}: expected {want} +-2, got {got}, full row {row:?}"
            );
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn lumos_complex_surface_blend_and_depth_readback() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        loop_state.upload_texture(
            &created, 401, 1, 1, &[255, 0, 0, 255],
            crate::texture::TextureOptions::default(),
        );
        loop_state.upload_texture(
            &created, 402, 1, 1, &[0, 255, 0, 255],
            crate::texture::TextureOptions::default(),
        );

        let vertices = |z| [
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, 1.0, z] },
        ];
        let request = |cache_id, poly_flags, c_alpha| ComplexSurfaceDrawRequest {
            diffuse: ComplexTextureLayer {
                cache_id,
                u_scale: 1.0,
                v_scale: 1.0,
                pan_x: 0.0,
                pan_y: 0.0,
            },
            light_map: None,
            fog_map: None,
            poly_flags,
            texture_fields: Some((1.0, 0.0, 1.0)),
            c_alpha,
            x_axis: [1.0, 0.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0, 0.0],
        };

        // A blue background makes the inverse-alpha blend visible. The later
        // green surface probes depth independently of color. An equal-depth
        // control demonstrates order dependence under LessEqual; it does not
        // establish that the affected map has coplanar geometry.
        for (flags, alpha, probe_z, expected) in [
            (0x8080_0048, 0, Some(0.9), [255u8, 0, 0, 0]),
            (0x8080_0048, 0, Some(0.5), [0, 255, 0, 255]),
            (0x8080_0048, 128, Some(0.9), [127, 0, 128, 192]),
            (0x0080_0048, 128, None, [127, 0, 128, 192]),
            (0x0080_0048, 128, Some(0.9), [0, 255, 0, 255]),
        ] {
            begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLUE);
            loop_state.queue_complex_surface(request(401, flags, alpha), &vertices(0.5));
            if let Some(z) = probe_z {
                loop_state.queue_complex_surface(request(402, 0, 255), &vertices(z));
            }
            assert!(unlock_frame(&created, &mut loop_state, false));
            let row = read_64px_row(&created, &target);
            let pixel = &row[32 * 4..32 * 4 + 4];
            for (channel, (&got, want)) in pixel.iter().zip(expected).enumerate() {
                assert!(got.abs_diff(want) <= 2,
                    "flags={flags:#010x} alpha={alpha} probe_z={probe_z:?} channel={channel}: expected {want} +-2, got {got}; pixel={pixel:?}");
            }
        }
    }

    #[test]
    #[ignore = "requires a real GPU adapter"]
    fn draw_arena_complex_light_and_fog_overwrites_preserve_prior_pixels() {
        let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("real GPU adapter");
        let options = texture::TextureOptions::default();
        let layer = |cache_id| ComplexTextureLayer {
            cache_id, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0,
        };
        let request = |id, light| ComplexSurfaceDrawRequest {
            diffuse: layer(1),
            light_map: if light { Some(layer(id)) } else { None },
            fog_map: if light { None } else { Some(layer(id)) },
            poly_flags: 0,
            texture_fields: Some((1.0, 0.0, 1.0)),
            c_alpha: 255,
            x_axis: [1.0, 0.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0, 0.0],
        };
        let vertices = |left, right| [
            draw::ComplexVertexInput { coords: [left, -1.0, 0.5] },
            draw::ComplexVertexInput { coords: [right, -1.0, 0.5] },
            draw::ComplexVertexInput { coords: [right, 1.0, 0.5] },
            draw::ComplexVertexInput { coords: [left, -1.0, 0.5] },
            draw::ComplexVertexInput { coords: [right, 1.0, 0.5] },
            draw::ComplexVertexInput { coords: [left, 1.0, 0.5] },
        ];
        for light in [true, false] {
            for encoded in [false, true] {
                let render = |overwrite| {
                    let mut renderer = RenderLoop::new();
                    let target = new_64px_target(&gpu);
                    begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
                    let diffuse = if light { [255, 255, 255, 255] } else { [0, 0, 0, 255] };
                    renderer.upload_texture(&gpu, 1, 1, 1, &diffuse, options);
                    renderer.upload_texture(&gpu, 2, 1, 1, &[127, 0, 0, 0], options);
                    renderer.upload_texture(&gpu, 3, 1, 1, &[0, 127, 0, 0], options);
                    renderer.queue_complex_surface(request(2, light), &vertices(-1.0, 0.0));
                    if encoded {
                        renderer.clear_z(&gpu);
                    }
                    if overwrite {
                        renderer.upload_texture(&gpu, 2, 1, 1, &[0, 127, 0, 0], options);
                    }
                    renderer.queue_complex_surface(request(if overwrite { 2 } else { 3 }, light), &vertices(0.0, 1.0));
                    assert!(unlock_frame(&gpu, &mut renderer, false));
                    read_64px_row(&gpu, &target)
                };
                let reference = render(false);
                let updated = render(true);
                let left = &reference[16 * 4..16 * 4 + 4];
                let right = &reference[48 * 4..48 * 4 + 4];
                assert_ne!(left, right, "light={light} encoded={encoded}");
                assert_eq!(&updated[16 * 4..16 * 4 + 4], left, "old light={light} encoded={encoded}");
                assert_eq!(&updated[48 * 4..48 * 4 + 4], right, "new light={light} encoded={encoded}");
            }
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn lumos_appear_untriggered_complex_surface_readback() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        for (id, texel) in [
            (411, [255, 0, 0, 255]),
            (412, [255, 0, 0, 128]),
            (413, [255, 0, 0, 64]),
            (414, [0, 0, 0, 32]),
            (415, [0, 255, 0, 255]),
        ] {
            loop_state.upload_texture(
                &created, id, 1, 1, &texel,
                crate::texture::TextureOptions::default(),
            );
        }
        let vertices = |z| [
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, 1.0, z] },
        ];
        let layer = |cache_id| ComplexTextureLayer {
            cache_id, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0,
        };
        let request = |cache_id, flags, fog_map| ComplexSurfaceDrawRequest {
            diffuse: layer(cache_id),
            light_map: None,
            fog_map,
            poly_flags: flags,
            texture_fields: Some((1.0, 0.0, 1.0)),
            c_alpha: 255,
            x_axis: [1.0, 0.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0, 0.0],
        };
        // LumosAppear | LumosAffected | NotSolid, optionally Occlude.
        // cAlpha=255 does not replace sampled alpha: 128-alpha red leaks
        // over blue. A fog-map alpha of 32 is doubled and added to the
        // 64-alpha diffuse, giving approximately the same effective alpha.
        for (diffuse, occlude, fog, probe, expected) in [
            (411, false, false, false, [0u8, 0, 255, 255]),
            (412, false, false, false, [127, 0, 128, 192]),
            (413, false, true, false, [127, 0, 128, 192]),
            (411, true, false, true, [0, 0, 255, 255]),
            (411, false, false, true, [0, 255, 0, 255]),
        ] {
            begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLUE);
            let flags = 0x00a0_0048 | if occlude { 0x8000_0000 } else { 0 };
            loop_state.queue_complex_surface(
                request(diffuse, flags, if fog { Some(layer(414)) } else { None }),
                &vertices(0.5),
            );
            if probe {
                loop_state.queue_complex_surface(request(415, 0, None), &vertices(0.9));
            }
            assert!(unlock_frame(&created, &mut loop_state, false));
            let row = read_64px_row(&created, &target);
            let pixel = &row[32 * 4..32 * 4 + 4];
            for (channel, (&got, want)) in pixel.iter().zip(expected).enumerate() {
                assert!(got.abs_diff(want) <= 2,
                    "diffuse={diffuse} occlude={occlude} fog={fog} probe={probe} channel={channel}: expected {want} +-2, got {got}; pixel={pixel:?}");
            }
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn lumos_disappear_pretrigger_opaque_candidate_readback() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        for (id, texel) in [
            (421, [128, 0, 0, 255]),
            (422, [64, 64, 64, 255]),
            (423, [0, 16, 0, 0]),
            (424, [0, 0, 255, 255]),
        ] {
            loop_state.upload_texture(
                &created, id, 1, 1, &texel,
                crate::texture::TextureOptions::default(),
            );
        }
        let vertices = |z| [
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, 1.0, z] },
        ];
        let layer = |cache_id| ComplexTextureLayer {
            cache_id, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0,
        };
        let request = |cache_id, flags, alpha, light_map, fog_map| ComplexSurfaceDrawRequest {
            diffuse: layer(cache_id),
            light_map,
            fog_map,
            poly_flags: flags,
            texture_fields: Some((1.0, 0.0, 1.0)),
            c_alpha: alpha,
            x_axis: [1.0, 0.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0, 0.0],
        };
        // Existing untriggered disappearing draw: Lumos+Occlude, alpha 0.
        // Candidate: clear both Lumos marker bits, alpha 255, keep Occlude.
        // Probe both with and without a farther surface to check depth.
        for candidate in [false, true] {
            for light in [false, true] {
                for fog in [false, true] {
                    for probe in [false, true] {
                        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
                        let segment = loop_state.frame_uniforms_segment_count() - 1;
                        created.queue.write_buffer(
                            loop_state.frame_uniforms_segment(segment).unwrap(),
                            std::mem::offset_of!(FrameUniforms, light_map_intensity) as u64,
                            &1.0f32.to_le_bytes(),
                        );
                        let flags = if candidate { 0x8000_0008 } else { 0x8080_0048 };
                        loop_state.queue_complex_surface(
                            request(421, flags, if candidate { 255 } else { 0 },
                                if light { Some(layer(422)) } else { None },
                                if fog { Some(layer(423)) } else { None }),
                            &vertices(0.5),
                        );
                        if probe {
                            loop_state.queue_complex_surface(
                                request(424, 0, 255, None, None), &vertices(0.9),
                            );
                        }
                        assert!(unlock_frame(&created, &mut loop_state, false));
                        let row = read_64px_row(&created, &target);
                        let pixel = &row[32 * 4..32 * 4 + 4];
                        let expected = [
                            if candidate && light { 64u8 } else { 128 },
                            if fog { 32 } else { 0 },
                            0,
                            if candidate { 255 } else { 0 },
                        ];
                        for (channel, (&got, want)) in pixel.iter().zip(expected).enumerate() {
                            assert!(got.abs_diff(want) <= 2,
                                "candidate={candidate} light={light} fog={fog} probe={probe} channel={channel}: expected {want} +-2, got {got}; pixel={pixel:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn lumos_overlay_is_not_transparent_at_zero_alpha() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        for (id, texel) in [
            (431, [0, 0, 255, 255]),
            (432, [255, 0, 0, 128]),
            (433, [0, 16, 0, 32]),
        ] {
            loop_state.upload_texture(
                &created, id, 1, 1, &texel,
                crate::texture::TextureOptions::default(),
            );
        }
        let vertices = |z| [
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, 1.0, z] },
        ];
        let layer = |cache_id| ComplexTextureLayer {
            cache_id, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0,
        };
        let request = |cache_id, flags, alpha, fog_map| ComplexSurfaceDrawRequest {
            diffuse: layer(cache_id),
            light_map: None,
            fog_map,
            poly_flags: flags,
            texture_fields: Some((1.0, 0.0, 1.0)),
            c_alpha: alpha,
            x_axis: [1.0, 0.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0, 0.0],
        };
        // Two distinct, coincident draws model a possible overlay, not a
        // claim that any particular map contains this geometry. The base is
        // blue; the overlay has red RGB, half texture alpha, and green fog.
        // Inverse-alpha Lumos blend makes cAlpha=0 select overlay RGB fully.
        for (flags, alpha, z, expected) in [
            (0x8080_0048, 0, 0.5, [255u8, 32, 0, 0]),
            (0x8000_0008, 255, 0.5, [255, 32, 0, 192]),
            (0x0080_0048, 128, 0.5, [159, 20, 96, 156]),
            (0x8080_0048, 0, 0.9, [0, 0, 255, 255]),
        ] {
            begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
            loop_state.queue_complex_surface(request(431, 0, 255, None), &vertices(0.5));
            loop_state.queue_complex_surface(request(432, flags, alpha, Some(layer(433))), &vertices(z));
            assert!(unlock_frame(&created, &mut loop_state, false));
            let row = read_64px_row(&created, &target);
            let pixel = &row[32 * 4..32 * 4 + 4];
            for (channel, (&got, want)) in pixel.iter().zip(expected).enumerate() {
                assert!(got.abs_diff(want) <= 2,
                    "flags={flags:#010x} alpha={alpha} z={z} channel={channel}: expected {want} +-2, got {got}; pixel={pixel:?}");
            }
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn opaque_tiles_depth_test_less_equal() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
        loop_state.upload_texture(
            &created,
            302,
            1,
            1,
            &[255, 0, 0, 255],
            crate::texture::TextureOptions::default(),
        );
        loop_state.upload_texture(
            &created,
            303,
            1,
            1,
            &[0, 0, 255, 255],
            crate::texture::TextureOptions::default(),
        );
        // Depth is z (identity modelviewproj), cleared to 1.0. Smaller z is
        // nearer. The near red tile (0.5) writes depth; the far blue tile
        // (0.9) fails LessEqual against it, so red stays.
        loop_state.queue_tile(full_row_tile(302, 0.5, 0));
        loop_state.queue_tile(full_row_tile(303, 0.9, 0));
        assert!(
            unlock_frame(&created, &mut loop_state, false),
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        let row = read_64px_row(&created, &target);
        assert_eq!(
            &row[32 * 4..32 * 4 + 4],
            &[255u8, 0, 0, 255],
            "expected the nearer red tile at column 32 to survive the farther blue one, full row {row:?}"
        );
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn clear_z_lets_later_far_tiles_draw_over_earlier_near_ones() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
        loop_state.upload_texture(
            &created,
            304,
            1,
            1,
            &[255, 0, 0, 255],
            crate::texture::TextureOptions::default(),
        );
        loop_state.upload_texture(
            &created,
            305,
            1,
            1,
            &[0, 0, 255, 255],
            crate::texture::TextureOptions::default(),
        );
        // Same tiles as opaque_tiles_depth_test_less_equal, with ClearZ
        // between them: the depth buffer is back at 1.0, so the far blue
        // tile passes LessEqual and overwrites the red one.
        loop_state.queue_tile(full_row_tile(304, 0.5, 0));
        loop_state.clear_z(&created);
        loop_state.queue_tile(full_row_tile(305, 0.9, 0));
        assert!(
            unlock_frame(&created, &mut loop_state, false),
            "expected unlock_frame to find the frame begin_offscreen_frame began"
        );
        let row = read_64px_row(&created, &target);
        assert_eq!(
            &row[32 * 4..32 * 4 + 4],
            &[0u8, 0, 255, 255],
            "expected blue to overwrite red at column 32 after clear_z, full row {row:?}"
        );
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn blit_frames_are_gamma_corrected_by_the_last_scene_gamma() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let dir = std::env::temp_dir().join(format!(
            "hp2_blit_gamma_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should be after the Unix epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("expected a writable temp directory");
        let mut loop_state = RenderLoop::new();
        loop_state.capture = Some(capture::FrameCapture::new(dir.clone(), String::new(), None));

        // Scene cleared to 64/255 gray; the last SetSceneNode's gamma is
        // 2.0, so the blit must output (64/255)^(1/2) = 0.501 -> 128.
        let gray = 64.0 / 255.0;
        begin_capture_only_frame(
            &created,
            &mut loop_state,
            2,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::Color {
                r: gray,
                g: gray,
                b: gray,
                a: 1.0,
            },
        );
        let mut scene = reference_perspective_scene();
        scene.gamma = 2.0;
        loop_state.set_scene_node(&created.device, &created.queue, &scene);
        assert!(unlock_frame(&created, &mut loop_state, true));

        let mut reader = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(dir.join("frame_000000.png"))
                .expect("expected frame_000000.png to be written"),
        ))
        .read_info()
        .expect("expected a valid PNG header");
        let mut buffer = vec![0; reader.output_buffer_size().expect("expected a frame size")];
        reader
            .next_frame(&mut buffer)
            .expect("expected the PNG pixel data to decode");
        for (index, channel) in buffer.iter().enumerate() {
            assert!(
                channel.abs_diff(128) <= 1,
                "byte {index}: expected gamma-corrected 128, got {channel} (full {buffer:?})"
            );
        }
        std::fs::remove_dir_all(&dir).expect("expected the temp capture dir to be removable");
    }

    /// One native-text glyph (8x1 raster, all 255) drawn through the atlas.
    fn native_text_test_layout(clip: bool, clip_x: f32) -> native_text::NativeTextLayout {
        native_text::NativeTextLayout {
            start_x: 0,
            start_y: 0,
            origin_x: 0.0,
            origin_y: 49.5,
            clip_x,
            clip_y: 100.0,
            clip,
            poly_flags: 0,
            color: [1.0, 1.0, 1.0, 1.0],
        }
    }

    fn native_text_test_glyph(draw_left: f64) -> native_text::NativeTextGlyph {
        native_text::NativeTextGlyph {
            key: text_atlas::GlyphKey {
                font_identity: "native-text-test-font".to_owned(),
                glyph: 7,
                raster_point_size_64: 64 * 12,
                antialias: true,
                subpixel: false,
            },
            draw_left,
            draw_top: 0.0,
            raster_width: 8,
            raster_height: 1,
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn native_text_glyph_draws_through_the_atlas() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        let glyphs = [native_text_test_glyph(0.0)];
        let layout = native_text_test_layout(false, 100.0);

        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
        let mut calls = 0usize;
        let mut rasterize = |_index: usize| {
            calls += 1;
            Some(vec![255u8; 8])
        };
        assert!(loop_state.draw_native_text(
            &created,
            &layout,
            &glyphs,
            &[],
            50.0,
            50.0,
            &mut rasterize,
        ));
        assert_eq!(calls, 1, "a cache miss must rasterize exactly once");
        assert!(unlock_frame(&created, &mut loop_state, false));
        let row = read_64px_row(&created, &target);
        assert!(row[2 * 4] > 200, "glyph column 2 should be lit: {row:?}");
        assert_eq!(
            row[60 * 4],
            0,
            "column 60 is past the glyph and must stay black"
        );

        // Second frame, same glyph: the atlas hit must not rasterize again.
        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
        let mut calls = 0usize;
        let mut rasterize = |_index: usize| {
            calls += 1;
            Some(vec![255u8; 8])
        };
        assert!(loop_state.draw_native_text(
            &created,
            &layout,
            &glyphs,
            &[],
            50.0,
            50.0,
            &mut rasterize,
        ));
        assert_eq!(calls, 0, "a cache hit must not rasterize");
        assert!(unlock_frame(&created, &mut loop_state, false));
        let row = read_64px_row(&created, &target);
        assert!(
            row[2 * 4] > 200,
            "cached glyph column 2 should still be lit"
        );
    }

    #[test]
    #[ignore = "needs a real GPU adapter"]
    fn native_text_survives_live_mipmap_changes() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        let glyphs = [native_text_test_glyph(0.0)];
        let layout = native_text_test_layout(false, 100.0);
        // Reuse the same glyph across both transitions: stale atlas hits must not hide it.
        for mipmaps in [true, false, true] {
            loop_state.set_quality(Quality {
                mipmaps, alpha_to_coverage: true, smooth_lightmaps: true,
                post: draw::WorldPost::default(), hdr: false,
            });
            begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
            assert!(loop_state.draw_native_text(
                &created, &layout, &glyphs, &[], 50.0, 50.0,
                &mut |_| Some(vec![255u8; 8]),
            ), "glyph submission after mipmaps={mipmaps}");
            assert!(unlock_frame(&created, &mut loop_state, false));
            let row = read_64px_row(&created, &target);
            assert!(row[2 * 4] > 200, "glyph disappeared after mipmaps={mipmaps}");
            assert_eq!(row[60 * 4], 0, "background must remain clear");
        }
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn native_text_rasterize_failure_queues_nothing() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        let glyphs = [native_text_test_glyph(0.0)];
        let layout = native_text_test_layout(false, 100.0);

        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
        let mut rasterize = |_index: usize| None;
        assert!(!loop_state.draw_native_text(
            &created,
            &layout,
            &glyphs,
            &[],
            50.0,
            50.0,
            &mut rasterize,
        ));
        assert!(unlock_frame(&created, &mut loop_state, false));
        let row = read_64px_row(&created, &target);
        assert!(
            row.chunks(4).all(|pixel| pixel == [0, 0, 0, 255]),
            "a failed draw must leave the clear color: {row:?}"
        );
    }

    #[test]
    #[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
    fn native_text_clipped_glyph_queues_no_tile() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device to be created");
        let mut loop_state = RenderLoop::new();
        let target = new_64px_target(&created);
        // Glyph starts at x=10, entirely right of clip_x=4: fully clipped.
        let glyphs = [native_text_test_glyph(10.0)];
        let layout = native_text_test_layout(true, 4.0);

        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
        let mut rasterize = |_index: usize| Some(vec![255u8; 8]);
        assert!(loop_state.draw_native_text(
            &created,
            &layout,
            &glyphs,
            &[],
            50.0,
            50.0,
            &mut rasterize,
        ));
        assert!(
            loop_state.batches.is_empty(),
            "a fully clipped glyph must queue no tile"
        );
    }
}
