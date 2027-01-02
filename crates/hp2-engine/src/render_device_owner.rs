//! Canonical Core ownership for render devices and their Rust GPU resources.

#[cfg(all(feature = "renderer-wgpu", hp2_native_text))]
use hp2_abi::engine::generated::TArrayRaw;
#[cfg(feature = "renderer-wgpu")]
use hp2_abi::engine::generated::{FMipmapBase, FSavedPoly, USDLViewport, UTexture};
use hp2_abi::{
    FColor, FPlane,
    engine::generated::{
        FCanvasTextLayout, FCanvasTextRequest, FSceneNode, FSurfaceFacet, FSurfaceInfo, FTextureInfo,
        FTransTexture, UClient, UFont, UObject, URenderDevice, UViewport, UWgpuRenderDevice,
    },
};
use hp2_core::{
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    core_class_specs::{
        NativeClassSpec, NativeRecordKind, StartupDefault, StartupProperty, StartupPropertyKind,
    },
    object_owner::ClassOps,
};
use std::{
    alloc::Layout,
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    ptr,
    rc::Rc,
};
#[cfg(feature = "renderer-wgpu")]
use std::{
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};
const OBJECT_FLAGS: u32 = 4 | 0x0008_0000 | 0x0000_4000 | 0x0400_0000;
const CLASS_ABSTRACT: u32 = 1;
const CLASS_CONFIG: u32 = 4;
const CPF_CONFIG: u32 = 0x0000_4000;
const BASE: ClassOps = NativeRecordKind::Subsystem.operations();
const BASE_OPERATIONS: ClassOps = {
    let mut operations = BASE;
    operations.destroy = destroy_render_device;
    operations
};
const WGPU_OPERATIONS: ClassOps = {
    let mut operations = BASE;
    operations.construct = construct_wgpu_device;
    operations.destroy = destroy_wgpu_device;
    operations
};
#[cfg(feature = "renderer-wgpu")]
static TEXT_DRAW_LOGGED: AtomicBool = AtomicBool::new(false);
#[cfg(all(feature = "renderer-wgpu", hp2_native_text))]
const NATIVE_TEXT_PAGE_SIZE: i32 = 1024;
#[cfg(all(feature = "renderer-wgpu", hp2_native_text))]
const NATIVE_TEXT_LAYOUT_MAGIC: u32 = 0x4E54_5854;

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
mod coretext_font_epoch {
    use std::{
        ffi::c_void,
        ptr,
        sync::{
            Once,
            atomic::{AtomicU64, Ordering},
        },
    };

    static REGISTER: Once = Once::new();
    static EPOCH: AtomicU64 = AtomicU64::new(0);

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFNotificationCenterGetLocalCenter() -> *const c_void;
        fn CFNotificationCenterGetDistributedCenter() -> *const c_void;
        fn CFNotificationCenterAddObserver(
            center: *const c_void,
            observer: *const c_void,
            callback: unsafe extern "C" fn(
                *const c_void,
                *mut c_void,
                *const c_void,
                *const c_void,
                *const c_void,
            ),
            name: *const c_void,
            object: *const c_void,
            suspension: isize,
        );
    }
    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        static kCTFontManagerRegisteredFontsChangedNotification: *const c_void;
    }

    unsafe extern "C" fn changed(
        _: *const c_void,
        _: *mut c_void,
        _: *const c_void,
        _: *const c_void,
        _: *const c_void,
    ) {
        EPOCH.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn current() -> u64 {
        REGISTER.call_once(|| unsafe {
            // The observer token and callback are process-lifetime statics. CoreText
            // posts process registrations locally and session changes distributed.
            let observer = (&raw const EPOCH).cast();
            let name = kCTFontManagerRegisteredFontsChangedNotification;
            for center in [CFNotificationCenterGetLocalCenter(), CFNotificationCenterGetDistributedCenter()] {
                CFNotificationCenterAddObserver(center, observer, changed, name, ptr::null(), 4);
            }
        });
        EPOCH.load(Ordering::Relaxed)
    }
}

#[cfg(feature = "renderer-wgpu")]
mod adapter;
mod canvas_text;
#[cfg(feature = "renderer-wgpu")]
mod cold_texture_trace;
mod draw;
mod lifecycle;
mod live_graphics;
#[cfg(feature = "renderer-wgpu")]
mod policy_device;
#[cfg(feature = "renderer-wgpu")]
mod policy_draw;
#[cfg(feature = "renderer-wgpu")]
mod policy_text;
#[cfg(feature = "renderer-wgpu")]
mod policy_texture;
#[cfg(feature = "renderer-wgpu")]
mod startup_graphics;

#[cfg(test)]
use canvas_text::canvas_text_tchar_units;
#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
use canvas_text::font_page_height;
#[cfg(all(feature = "renderer-wgpu", feature = "text-freetype", not(hp2_text_coretext)))]
use canvas_text::freetype_font_pages;
#[cfg(all(feature = "renderer-wgpu", hp2_native_text))]
use canvas_text::fstring_units;
pub(crate) use canvas_text::try_native_canvas_text;
pub(crate) use draw::{
    clear_z, draw_2d_line, draw_3d_line, draw_complex_surface, draw_tile, draw_triangles, end_flash, flush,
    global_clear_z, max_vertices, pop_hit, precache_texture, push_hit, set_scene_node,
};
#[cfg(all(test, feature = "renderer-wgpu", feature = "compiled-script-catalog"))]
pub(crate) use lifecycle::contract_offscreen_frame;
#[cfg(any(feature = "native-window", hp2_browser_host))]
pub(crate) use lifecycle::create_for_viewport;
#[cfg(all(test, feature = "compiled-script-catalog"))]
pub(crate) use lifecycle::draw_stats;
#[cfg(feature = "renderer-wgpu")]
use lifecycle::runtime;
#[cfg(feature = "native-window")]
pub(crate) use lifecycle::{
    commit_fullscreen_targets, max_texture_dimension_2d, prepare_fullscreen_targets, set_res,
};
use lifecycle::{construct_wgpu_device, destroy_render_device, destroy_wgpu_device};
pub(crate) use lifecycle::{exec, get_stats, state};
pub use lifecycle::{lock, read_pixels, unlock};
#[cfg(feature = "renderer-wgpu")]
use live_graphics::{DRAW_DISTANCE, apply_engine_quality, wgpu_quality};
#[cfg(feature = "renderer-wgpu")]
pub(crate) use live_graphics::{
    LiveGraphicsSnapshot, commit_global_graphics_preference, global_live_graphics_snapshot,
    restore_global_anisotropy, restore_global_msaa, restore_global_vsync, set_global_anisotropy,
    set_global_msaa, set_global_quality, set_global_vsync_mode, set_global_world_scale,
    world_scale_unavailable,
};
pub(crate) use live_graphics::{
    QUALITY_COUNT, QUALITY_KEYS, QUALITY_SECTION, begin_scaled_world, bloom_strength, draw_distance,
    end_scaled_world, quality_settings, set_bloom_strength, set_draw_distance,
};
#[cfg(all(test, feature = "renderer-wgpu"))]
use policy_texture::expand_clamped_rgba7;
#[cfg(feature = "renderer-wgpu")]
use startup_graphics::{
    apply_startup_scene, fallback_apply, persisted_world_scale_percent, read_startup_graphics,
};
#[cfg(all(test, feature = "renderer-wgpu"))]
use startup_graphics::{parse_startup_graphics, tolerant_startup_graphics};

const BACKENDS: &[&str] = &["Auto", "Metal", "Vulkan", "Dx12", "Gl"];
const VSYNCS: &[&str] = &["Off", "On", "Adaptive"];

const fn config_property(
    name: &'static str,
    kind: StartupPropertyKind,
    category: &'static str,
    offset: usize,
) -> StartupProperty {
    StartupProperty {
        name,
        kind,
        category,
        property_flags: CPF_CONFIG,
        object_flags: 4,
        inner_name: None,
        offset,
        array_dim: 1,
    }
}

const fn bit_property(name: &'static str, category: &'static str, bit: usize) -> StartupProperty {
    config_property(name, StartupPropertyKind::Bool { bit_mask: 1u32 << (bit % 8) }, category, bit / 8)
}

const RENDER_DEVICE_PROPERTIES: &[StartupProperty] = &[
    bit_property("VolumetricLighting", "Client", URenderDevice::VOLUMETRIC_LIGHTING_BIT),
    bit_property("ShinySurfaces", "Client", URenderDevice::SHINY_SURFACES_BIT),
    bit_property("Coronas", "Client", URenderDevice::CORONAS_BIT),
    bit_property("HighDetailActors", "Client", URenderDevice::HIGH_DETAIL_ACTORS_BIT),
    config_property(
        "Description",
        StartupPropertyKind::String,
        "Client",
        std::mem::offset_of!(URenderDevice, description),
    ),
    config_property(
        "DescFlags",
        StartupPropertyKind::Int,
        "Client",
        std::mem::offset_of!(URenderDevice, desc_flags),
    ),
    bit_property("DetailTextures", "Client", URenderDevice::DETAIL_TEXTURES_BIT),
];

const WGPU_PROPERTIES: &[StartupProperty] = &[
    config_property(
        "Backend",
        StartupPropertyKind::ByteEnum { name: "Backends", values: BACKENDS },
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, backend),
    ),
    config_property(
        "OneXBlending",
        StartupPropertyKind::Bool { bit_mask: 1 },
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, one_x_blending),
    ),
    config_property(
        "ActorXBlending",
        StartupPropertyKind::Bool { bit_mask: 1 },
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, actor_x_blending),
    ),
    config_property(
        "GammaMultiplier",
        StartupPropertyKind::Float,
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, gamma_multiplier),
    ),
    config_property(
        "GammaMultiplierUED",
        StartupPropertyKind::Float,
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, gamma_multiplier_ued),
    ),
    config_property(
        "UseVSync",
        StartupPropertyKind::ByteEnum { name: "VSyncs", values: VSYNCS },
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, use_v_sync),
    ),
    config_property(
        "RenderScale",
        StartupPropertyKind::Float,
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, render_scale),
    ),
    config_property(
        "UseAA",
        StartupPropertyKind::Bool { bit_mask: 1 },
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, use_aa),
    ),
    config_property(
        "NumAASamples",
        StartupPropertyKind::Int,
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, num_aa_samples),
    ),
    config_property(
        "MaxAnisotropy",
        StartupPropertyKind::Float,
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, max_anisotropy),
    ),
    config_property(
        "UseSRGBTextures",
        StartupPropertyKind::Bool { bit_mask: 1 },
        "Options",
        std::mem::offset_of!(UWgpuRenderDevice, use_srgb_textures),
    ),
];

const RENDER_DEVICE_DEFAULTS: &[StartupDefault] = &[];
const WGPU_DEFAULTS: &[StartupDefault] = &[
    StartupDefault::SetByte { field: "Backend", value: 0 },
    StartupDefault::SetBool { field: "OneXBlending", value: true },
    StartupDefault::SetBool { field: "ActorXBlending", value: true },
    StartupDefault::SetFloat { field: "GammaMultiplier", value: 1.75 },
    StartupDefault::SetFloat { field: "GammaMultiplierUED", value: 1.75 },
    StartupDefault::SetByte { field: "UseVSync", value: crate::sys::DEFAULT_USE_VSYNC },
    StartupDefault::SetFloat { field: "RenderScale", value: 1.0 },
    StartupDefault::SetBool { field: "UseAA", value: true },
    StartupDefault::SetInt { field: "NumAASamples", value: 4 },
    StartupDefault::SetFloat { field: "MaxAnisotropy", value: 16.0 },
    StartupDefault::SetBool { field: "UseSRGBTextures", value: false },
];

/// The canonical render-device class declarations, in superclass-first order.
pub(crate) static NATIVE_CLASSES: &[NativeClassSpec] = &[
    NativeClassSpec {
        short_name: "RenderDevice",
        package: "Engine",
        super_name: Some("Subsystem"),
        within: "Object",
        flags: CLASS_ABSTRACT | CLASS_CONFIG,
        object_flags: OBJECT_FLAGS,
        config: "System",
        guid: [0; 4],
        kind: NativeRecordKind::Subsystem,
        layout: Some(native_layout::<URenderDevice>(URenderDevice::NATIVE_ALIGNMENT)),
        operations: Some(BASE_OPERATIONS),
        properties: RENDER_DEVICE_PROPERTIES,
        defaults: RENDER_DEVICE_DEFAULTS,
    },
    NativeClassSpec {
        short_name: "WgpuRenderDevice",
        package: "WgpuDrv",
        super_name: Some("Engine.RenderDevice"),
        within: "Object",
        flags: CLASS_CONFIG,
        object_flags: OBJECT_FLAGS,
        config: "System",
        guid: [0; 4],
        kind: NativeRecordKind::Subsystem,
        layout: Some(native_layout::<UWgpuRenderDevice>(UWgpuRenderDevice::NATIVE_ALIGNMENT)),
        operations: Some(WGPU_OPERATIONS),
        properties: WGPU_PROPERTIES,
        defaults: WGPU_DEFAULTS,
    },
];

const fn native_layout<T>(alignment: usize) -> Layout {
    match Layout::from_size_align(std::mem::size_of::<T>(), alignment) {
        Ok(layout) => layout,
        Err(_) => panic!("render-device class alignment is invalid"),
    }
}

/// Rust-owned GPU and provider state, keyed by canonical Core object identity.
#[derive(Default)]
pub(crate) struct RenderOwnerState {
    resources: RefCell<HashMap<usize, Rc<RenderRuntime>>>,
    // Canonical GRenderDevice: the last successfully initialized viewport device.
    global_device: Cell<*mut URenderDevice>,
}

struct RenderRuntime {
    busy: Cell<bool>,
    #[cfg(feature = "renderer-wgpu")]
    resources: RefCell<Option<RenderResources>>,
}

#[cfg(feature = "renderer-wgpu")]
struct RenderResources {
    generation: u64,
    loop_state: hp2_wgpu::RenderLoop,
    persisted_world_scale_loaded: bool,
    startup_requested_scale: Option<u8>,
    persisted_graphics: Option<StartupGraphics>,
    startup_warnings: StartupWarnings,
    persisted_graphics_loaded: bool,
    created: Option<hp2_wgpu::CreatedDevice>,
    rgba7_scratch: Vec<u8>,
    #[cfg(hp2_native_text)]
    text: TextResources,
    #[cfg(hp2_metal_view)]
    metal_view: Option<NonNull<c_void>>,
}

#[cfg(all(feature = "renderer-wgpu", hp2_native_text))]
#[derive(Default)]
struct TextResources {
    #[cfg(hp2_text_coretext)]
    coretext: Option<CoreTextState>,
    #[cfg(hp2_text_freetype)]
    freetype: Option<FreeTypeState>,
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
struct CoreTextState {
    scratch: hp2_render::native_text_layout_coretext_host::Hp2TextLayoutCoreTextScratch,
    status: i32,
    ready: bool,
    layouts: HashMap<usize, OwnedCanvasTextLayout>,
    measure_cache: Vec<(CoreTextMeasureKey, OwnedCanvasTextLayout)>,
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
struct OwnedCanvasTextLayout {
    record: Box<FCanvasTextLayout>,
    layout: Box<hp2_render::native_text_layout_coretext::Layout>,
    measure_key: Option<CoreTextMeasureKey>,
    draw_cache: Option<Box<NativeTextDrawCache>>,
}

// Only invisible measurement layouts are retained. All request fields that can
// influence provider output are included, rather than keying by a UFont address.
#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
#[derive(PartialEq, Eq)]
struct CoreTextMeasureKey<T = Vec<u32>> {
    text: T,
    name: T,
    family: T,
    values: CoreTextMeasureValues,
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
#[derive(Clone, Copy, PartialEq, Eq)]
struct CoreTextMeasureValues {
    font: usize,
    provider_epoch: u64,
    font_height: i32,
    page_count: i32,
    bitmap_size: i32,
    floats: [u32; 9],
    integers: [i32; 3],
    flags: [u32; 5],
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
impl<'a> CoreTextMeasureKey<&'a [u32]> {
    unsafe fn new(
        request: &hp2_render::native_text_layout_coretext::Hp2TextLayoutCoreTextRequest,
        name: &'a [u32],
        family: &'a [u32],
    ) -> Option<Self> {
        if request.poly_flags & crate::canvas_text::PF_INVISIBLE == 0 || request.unit_bytes != 4 {
            return None;
        }
        let length = usize::try_from(request.length).ok()?;
        // Keep the idle cache bounded even for untrusted script text and font names.
        if length > 512 || name.len() > 512 || family.len() > 512 || request.text.is_null() {
            return None;
        }
        // SAFETY: the caller keeps the projected UFont and its pages live.
        let bitmap_size = if family.is_empty() && !hp2_render::native_text_layout::known_package(name) {
            unsafe {
                hp2_render::native_text_layout::legacy_bitmap_size(
                    request.font,
                    request.page_count,
                    font_page_height,
                )
            }
        } else {
            0
        };
        // SAFETY: the projected request points to `length` aligned TCHAR units.
        let text = unsafe { std::slice::from_raw_parts(request.text.cast::<u32>(), length) };
        Some(Self {
            text,
            name,
            family,
            values: CoreTextMeasureValues {
                font: request.font as usize,
                provider_epoch: coretext_font_epoch::current(),
                font_height: request.font_height,
                page_count: request.page_count,
                bitmap_size,
                floats: [
                    request.scale.to_bits(),
                    request.space_x.to_bits(),
                    request.space_y.to_bits(),
                    request.clip_x.to_bits(),
                    request.clip_y.to_bits(),
                    request.color[0].to_bits(),
                    request.color[1].to_bits(),
                    request.color[2].to_bits(),
                    request.color[3].to_bits(),
                ],
                integers: [request.start_x, request.start_y, request.visible],
                flags: [
                    request.ampersand.into(),
                    request.center.into(),
                    request.wrapped.into(),
                    request.poly_flags,
                    request.clip.into(),
                ],
            },
        })
    }

    fn to_owned_key(&self) -> CoreTextMeasureKey {
        CoreTextMeasureKey {
            text: self.text.to_vec(),
            name: self.name.to_vec(),
            family: self.family.to_vec(),
            values: self.values,
        }
    }
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
impl CoreTextMeasureKey {
    fn matches(&self, key: &CoreTextMeasureKey<&[u32]>) -> bool {
        self.values == key.values
            && self.text == key.text
            && self.name == key.name
            && self.family == key.family
    }
}

#[cfg(all(test, feature = "renderer-wgpu", hp2_text_coretext))]
#[test]
fn coretext_measure_key_tracks_font_and_layout_inputs() {
    use hp2_render::native_text_layout_coretext::Hp2TextLayoutCoreTextRequest;
    let text = [b'A' as u32, b'B' as u32];
    let name: Vec<u32> = "medinkfont".chars().map(u32::from).collect();
    let family: Vec<u32> = "Helvetica".chars().map(u32::from).collect();
    let mut request = Hp2TextLayoutCoreTextRequest {
        text: text.as_ptr().cast(),
        length: 2,
        unit_bytes: 4,
        name: name.as_ptr().cast(),
        name_length: name.len(),
        family: family.as_ptr().cast(),
        family_length: family.len(),
        font: std::ptr::dangling::<u8>().cast(),
        font_height: 14,
        page_count: 0,
        scale: 1.,
        space_x: 0.,
        space_y: 0.,
        clip_x: 100.,
        clip_y: 100.,
        color: [1.; 4],
        start_x: 0,
        start_y: 0,
        visible: 2,
        ampersand: 0,
        center: 0,
        wrapped: 0,
        poly_flags: crate::canvas_text::PF_INVISIBLE,
        clip: 0,
    };
    // SAFETY: the text is live and an explicit family avoids reading font pages.
    unsafe {
        let original = CoreTextMeasureKey::new(&request, &name, &family).unwrap();
        let owned = original.to_owned_key();
        assert!(owned.matches(&original));
        let mut different_epoch = original.values;
        different_epoch.provider_epoch = different_epoch.provider_epoch.wrapping_add(1);
        let expired = CoreTextMeasureKey {
            text: original.text,
            name: original.name,
            family: original.family,
            values: different_epoch,
        };
        assert!(!owned.matches(&expired), "font registry changes invalidate cached measurements");
        assert!(CoreTextMeasureKey::new(&request, &name, &family).unwrap() == original);
        request.scale = 1.5;
        assert!(CoreTextMeasureKey::new(&request, &name, &family).unwrap() != original);
        request.scale = 1.;
        request.font_height = 18;
        assert!(CoreTextMeasureKey::new(&request, &name, &family).unwrap() != original);
        request.font_height = 14;
        assert!(CoreTextMeasureKey::new(&request, &name, &[b'X' as u32]).unwrap() != original);
        request.poly_flags = 0;
        assert!(CoreTextMeasureKey::new(&request, &name, &family).is_none());
    }
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
struct NativeTextDrawCache {
    glyphs: Vec<hp2_wgpu::native_text::NativeTextGlyph>,
    underlines: Vec<hp2_wgpu::native_text::NativeTextUnderline>,
    raster: Vec<TextRaster>,
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
#[derive(Clone, Copy)]
struct TextRaster {
    font: *const c_void,
    glyph: u16,
    bounds: [f64; 4],
    drawable: bool,
}
#[cfg(all(feature = "renderer-wgpu", feature = "text-freetype", not(hp2_text_coretext)))]
struct FreeTypeState {
    ready: bool,
    layouts: HashMap<usize, OwnedFreeTypeCanvasTextLayout>,
}

#[cfg(all(feature = "renderer-wgpu", feature = "text-freetype", not(hp2_text_coretext)))]
struct OwnedFreeTypeCanvasTextLayout {
    record: Box<FCanvasTextLayout>,
    layout: Box<hp2_render::native_text_layout_freetype::Layout>,
    host: Box<hp2_render::native_text_layout_freetype_host::Hp2TextLayoutFreeTypeHost>,
    draw_cache: Option<Box<FreeTypeDrawCache>>,
}

#[cfg(all(feature = "renderer-wgpu", feature = "text-freetype", not(hp2_text_coretext)))]
struct FreeTypeDrawCache {
    glyphs: Vec<hp2_wgpu::native_text::NativeTextGlyph>,
    underlines: Vec<hp2_wgpu::native_text::NativeTextUnderline>,
    raster: Vec<hp2_render::native_text_layout_freetype::Hp2TextLayoutFreeTypePlacement>,
}

#[cfg(all(feature = "renderer-wgpu", feature = "text-freetype", not(hp2_text_coretext)))]
impl OwnedFreeTypeCanvasTextLayout {
    fn valid(&self) -> bool {
        self.record.magic == NATIVE_TEXT_LAYOUT_MAGIC && !self.record.raw.is_null()
    }
}

#[cfg(feature = "renderer-wgpu")]
#[derive(Clone, Copy, Default)]
#[cfg_attr(
    not(hp2_native_text),
    expect(dead_code, reason = "the fields are read only when a native text backend draws the layout")
)]
struct TextLayoutFields {
    start_x: i32,
    start_y: i32,
    origin_x: f32,
    origin_y: f32,
    clip_x: f32,
    clip_y: f32,
    clip: bool,
    poly_flags: u32,
    color: [f32; 4],
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
impl CoreTextState {
    fn new() -> Self {
        let mut scratch = hp2_render::native_text_layout_coretext_host::Hp2TextLayoutCoreTextScratch::new();
        let services = hp2_render::native_text_layout_coretext_host::services();
        let status = unsafe {
            hp2_render::native_text_layout_coretext_host::probe_availability(
                &services,
                std::ptr::from_mut(&mut scratch).cast(),
            )
        };
        Self { scratch, status, ready: status == 0, layouts: HashMap::new(), measure_cache: Vec::new() }
    }
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
impl OwnedCanvasTextLayout {
    fn valid(&self) -> bool {
        self.record.magic == 0x4E54_5854 && !self.record.raw.is_null()
    }
}
#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
fn coretext_draw_cache(
    layout: &hp2_render::native_text_layout_coretext::Layout,
) -> RuntimeResult<NativeTextDrawCache> {
    use hp2_render::native_text_layout_coretext as text;
    let view = layout.view();
    if (view.glyph_count != 0 && view.glyphs.is_null())
        || (view.underline_count != 0 && view.underlines.is_null())
    {
        return Err(RuntimeError::new("Native text layout has invalid provider spans"));
    }
    let placements = unsafe { std::slice::from_raw_parts(view.glyphs, view.glyph_count) };
    let mut glyphs = Vec::with_capacity(placements.len());
    let mut raster = Vec::with_capacity(placements.len());
    for placement in placements {
        let drawable = placement.drawable != 0;
        if !drawable {
            continue;
        }
        let Some(rect) = text::rectangle(placement.bounds, true, NATIVE_TEXT_PAGE_SIZE) else {
            return Err(RuntimeError::new("Native text glyph raster bounds are invalid"));
        };
        if placement.identity_len != 0 && placement.identity.is_null() {
            return Err(RuntimeError::new("Native text glyph has no font identity"));
        }
        let identity = if placement.identity_len == 0 {
            String::new()
        } else {
            String::from_utf8_lossy(unsafe {
                std::slice::from_raw_parts(placement.identity, placement.identity_len)
            })
            .into_owned()
        };
        let offset = text::offset(placement.position, placement.bounds);
        glyphs.push(hp2_wgpu::native_text::NativeTextGlyph {
            key: hp2_wgpu::text_atlas::GlyphKey {
                font_identity: identity,
                glyph: u32::from(placement.key_glyph),
                raster_point_size_64: placement.point_size64,
                antialias: placement.antialias != 0,
                subpixel: placement.subpixel != 0,
            },
            draw_left: offset[0],
            draw_top: offset[1],
            raster_width: rect[2] as u32,
            raster_height: rect[3] as u32,
        });
        raster.push(TextRaster {
            font: placement.font,
            glyph: placement.glyph,
            bounds: placement.bounds,
            drawable,
        });
    }
    let underlines = unsafe { std::slice::from_raw_parts(view.underlines, view.underline_count) }
        .iter()
        .map(|underline| hp2_wgpu::native_text::NativeTextUnderline {
            start: underline.start,
            end: underline.end,
            baseline: underline.baseline,
            position: underline.position,
            thickness: underline.thickness,
        })
        .collect();
    Ok(NativeTextDrawCache { glyphs, underlines, raster })
}
#[cfg(all(feature = "renderer-wgpu", feature = "text-freetype", not(hp2_text_coretext)))]
fn freetype_draw_cache(
    layout: &hp2_render::native_text_layout_freetype::Layout,
) -> RuntimeResult<FreeTypeDrawCache> {
    let mut glyphs = Vec::with_capacity(layout.glyphs.len());
    let mut raster = Vec::with_capacity(layout.glyphs.len());
    for (index, placement) in layout.glyphs.iter().enumerate() {
        if placement.drawable == 0 {
            continue;
        }
        let Some(rect) =
            hp2_render::native_text_layout::raster_rectangle(placement.bounds, true, NATIVE_TEXT_PAGE_SIZE)
        else {
            return Err(RuntimeError::new("FreeType text glyph raster bounds are invalid"));
        };
        let Some((identity, length)) = layout.identity(index) else {
            return Err(RuntimeError::new("FreeType text glyph has no font identity"));
        };
        if length != 0 && identity.is_null() {
            return Err(RuntimeError::new("FreeType text glyph has an invalid font identity"));
        }
        let identity = if length == 0 {
            String::new()
        } else {
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(identity, length) }).into_owned()
        };
        let offset = hp2_render::native_text_layout::draw_offset(placement.position, placement.bounds);
        glyphs.push(hp2_wgpu::native_text::NativeTextGlyph {
            key: hp2_wgpu::text_atlas::GlyphKey {
                font_identity: identity,
                glyph: placement.glyph,
                raster_point_size_64: placement.size64,
                antialias: true,
                subpixel: false,
            },
            draw_left: offset[0],
            draw_top: offset[1],
            raster_width: rect[2] as u32,
            raster_height: rect[3] as u32,
        });
        raster.push(*placement);
    }
    let underlines = layout
        .underlines
        .iter()
        .map(|underline| hp2_wgpu::native_text::NativeTextUnderline {
            start: underline.start,
            end: underline.end,
            baseline: underline.baseline,
            position: underline.position,
            thickness: underline.thickness,
        })
        .collect();
    Ok(FreeTypeDrawCache { glyphs, underlines, raster })
}

impl RenderRuntime {
    fn new() -> Self {
        Self {
            busy: Cell::new(false),
            #[cfg(feature = "renderer-wgpu")]
            resources: RefCell::new(Some(RenderResources::new())),
        }
    }

    #[cfg(feature = "renderer-wgpu")]
    fn lease(self: &Rc<Self>) -> RuntimeResult<RenderLease> {
        if self.busy.replace(true) {
            return Err(RuntimeError::new("Canonical render device is already in use"));
        }
        let resources = self.resources.borrow_mut().take();
        let Some(resources) = resources else {
            self.busy.set(false);
            return Err(RuntimeError::new("Canonical render device resources are unavailable"));
        };
        Ok(RenderLease { runtime: self.clone(), resources: Some(resources) })
    }
}

#[cfg(feature = "renderer-wgpu")]
fn next_graphics_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.try_update(std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed, |n| {
        n.checked_add(1)
    })
    .expect("render device generations exhausted")
}

#[cfg(feature = "renderer-wgpu")]
impl RenderResources {
    fn new() -> Self {
        Self {
            generation: next_graphics_generation(),
            loop_state: hp2_wgpu::RenderLoop::new(),
            persisted_world_scale_loaded: false,
            startup_requested_scale: None,
            persisted_graphics: None,
            startup_warnings: StartupWarnings::default(),
            persisted_graphics_loaded: false,
            created: None,
            rgba7_scratch: Vec::new(),
            #[cfg(hp2_native_text)]
            text: TextResources::default(),
            #[cfg(hp2_metal_view)]
            metal_view: None,
        }
    }

    fn release_device(&mut self) {
        self.generation = next_graphics_generation();
        self.loop_state = hp2_wgpu::RenderLoop::new();
        self.persisted_world_scale_loaded = false;
        self.startup_requested_scale = None;
        self.persisted_graphics = None;
        self.startup_warnings = StartupWarnings::default();
        self.persisted_graphics_loaded = false;
        self.created = None;
    }
}

#[cfg(feature = "renderer-wgpu")]
struct RenderLease {
    runtime: Rc<RenderRuntime>,
    resources: Option<RenderResources>,
}

#[cfg(feature = "renderer-wgpu")]
impl RenderLease {
    fn resources(&mut self) -> &mut RenderResources {
        self.resources.as_mut().expect("render resource lease owns its resources")
    }
}

#[cfg(feature = "renderer-wgpu")]
impl Drop for RenderLease {
    fn drop(&mut self) {
        let resources = self.resources.take().expect("render resource lease is restored once");
        *self.runtime.resources.borrow_mut() = Some(resources);
        self.runtime.busy.set(false);
    }
}

impl RenderOwnerState {
    fn register(&self, object: usize) -> RuntimeResult<()> {
        let mut resources = self.resources.borrow_mut();
        if resources.contains_key(&object) {
            return Err(RuntimeError::new("Canonical render device is already registered"));
        }
        resources.insert(object, Rc::new(RenderRuntime::new()));
        Ok(())
    }

    #[cfg(feature = "renderer-wgpu")]
    fn runtime(&self, object: usize) -> RuntimeResult<Rc<RenderRuntime>> {
        self.resources
            .borrow()
            .get(&object)
            .cloned()
            .ok_or_else(|| RuntimeError::new("Canonical render device is not registered"))
    }

    fn unregister(&self, object: usize) -> RuntimeResult<()> {
        let mut resources = self.resources.borrow_mut();
        let Some(runtime) = resources.get(&object) else {
            return Err(RuntimeError::new("Canonical render device is not registered"));
        };
        if runtime.busy.get() {
            return Err(RuntimeError::new("Cannot destroy a leased canonical render device"));
        }
        resources.remove(&object);
        if self.global_device.get() as usize == object {
            self.global_device.set(ptr::null_mut());
        }
        Ok(())
    }
}

#[cfg(feature = "renderer-wgpu")]
fn with_policy(
    mut adapter: CorePolicy<'_>,
    action: hp2_wgpu::driver_policy::Hp2WgpuDriverAction,
) -> RuntimeResult<i64> {
    adapter.action = action;
    hp2_wgpu::driver_policy::run_with(adapter, action)
}

#[cfg(feature = "renderer-wgpu")]
#[derive(Clone, Default)]
struct RawMip {
    width: u32,
    height: u32,
    data: *const u8,
    len: usize,
}

#[cfg(feature = "renderer-wgpu")]
#[derive(Default)]
struct CallState {
    frame: *mut FSceneNode,
    info: *mut FTextureInfo,
    points: *mut *mut FTransTexture,
    indices: *mut u16,
    num_points: i32,
    num_indices: i32,
    poly_flags: u32,
    upload_poly_flags: u32,
    line_flags: u32,
    p1: [f32; 3],
    p2: [f32; 3],
    tile: [f32; 9],
    color: [f32; 4],
    surface: *mut FSurfaceInfo,
    facet: *mut FSurfaceFacet,
    c_alpha: u8,
    current_poly: *mut FSavedPoly,
    current_mip: *mut FMipmapBase,
    raw_mips: Vec<RawMip>,
    vertices: Vec<hp2_wgpu::draw::GouraudVertexInput>,
    complex_vertices: Vec<hp2_wgpu::draw::ComplexVertexInput>,
    output_count: usize,
    indexed: bool,
    cache_id: u64,
    sampler_flags: u32,
    has_texture: bool,
    texture_alpha: f32,
    diffuse: f32,
    specular: f32,
    light_cache_id: u64,
    fog_cache_id: u64,
    diffuse_cache_id: u64,
    has_light: bool,
    has_fog: bool,
    light_material: hp2_wgpu::ComplexTextureLayer,
    fog_material: hp2_wgpu::ComplexTextureLayer,
    x_axis: [f32; 4],
    y_axis: [f32; 4],
    text_request: *const FCanvasTextRequest,
    text_layout: *mut FCanvasTextLayout,
    text_layout_output: *mut *mut FCanvasTextLayout,
    text_measure: *mut i32,
    text_measure_height: *mut i32,
    text_drawn: bool,
    text_glyph_count: usize,
    text_underline_count: usize,
    text_fields: Option<TextLayoutFields>,
    #[cfg(hp2_text_coretext)]
    text_core_request: Option<hp2_render::native_text_layout_coretext::Hp2TextLayoutCoreTextRequest>,
    #[cfg(hp2_text_freetype)]
    text_freetype_request: Option<hp2_render::native_text_layout_freetype::Hp2TextLayoutFreeTypeRequest>,
    #[cfg(hp2_native_text)]
    text_name: Vec<u32>,
    #[cfg(hp2_native_text)]
    text_family: Vec<u32>,
    scene: Option<hp2_wgpu::SceneFrame>,
}

#[cfg(feature = "renderer-wgpu")]
#[derive(Clone)]
struct CorePolicy<'a> {
    access: CoreAccess<'a>,
    device: *mut UWgpuRenderDevice,
    viewport: *mut USDLViewport,
    runtime: Rc<RenderRuntime>,
    width: i32,
    height: i32,
    pixel_width: Cell<i32>,
    pixel_height: Cell<i32>,
    #[cfg(feature = "native-window")]
    logical_width: Cell<i32>,
    logical_height: Cell<i32>,
    screen_clear: [f32; 4],
    blit: bool,
    action: hp2_wgpu::driver_policy::Hp2WgpuDriverAction,
    call: Rc<RefCell<CallState>>,
}

#[cfg(feature = "renderer-wgpu")]
fn policy<'a>(
    access: CoreAccess<'a>,
    device: *mut UWgpuRenderDevice,
    viewport: *mut USDLViewport,
    width: i32,
    height: i32,
) -> RuntimeResult<CorePolicy<'a>> {
    let runtime = runtime(access, device)?;
    let width = width.max(1);
    let height = height.max(1);
    Ok(CorePolicy {
        access,
        device,
        viewport,
        runtime,
        width,
        height,
        pixel_width: Cell::new(width),
        pixel_height: Cell::new(height),
        #[cfg(feature = "native-window")]
        logical_width: Cell::new(width),
        logical_height: Cell::new(height),
        screen_clear: [0.0, 0.0, 0.0, 1.0],
        blit: true,
        action: hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Init,
        call: Rc::new(RefCell::new(CallState::default())),
    })
}

#[cfg(feature = "renderer-wgpu")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StartupGraphics {
    msaa: i32,
    anisotropy: u16,
    vsync: u8,
}

#[cfg(feature = "renderer-wgpu")]
#[derive(Clone, Debug, Default)]
struct StartupWarnings {
    vsync: Option<String>,
    msaa: Option<String>,
    anisotropy: Option<String>,
    scale: Option<String>,
}

#[cfg(all(test, feature = "renderer-wgpu"))]
mod persisted_world_scale_tests {
    #[test]
    fn validated_percent_accepts_saved_slider_and_launcher_values() {
        for (value, expected) in [(0.5, 50), (0.67, 67), (0.75, 75), (1.0, 100), (2.0, 200)] {
            assert_eq!(super::persisted_world_scale_percent(value).unwrap(), expected);
        }
        for value in [f32::NAN, f32::INFINITY, 0.0, 2.01, 0.505] {
            assert!(super::persisted_world_scale_percent(value).is_err());
        }
    }
}

#[cfg(all(test, feature = "renderer-wgpu"))]
mod live_graphics_wrapper_tests;

#[cfg(all(test, feature = "renderer-wgpu"))]
mod render_host_contracts;

#[cfg(all(test, feature = "renderer-wgpu", feature = "compiled-script-catalog"))]
mod p8_upload_tests;

#[cfg(all(test, feature = "renderer-wgpu", feature = "compiled-script-catalog"))]
mod content_texture_tests;

#[cfg(test)]
mod canvas_text_tchar_tests {
    #[test]
    fn utf16_surrogate_pair_is_one_native_scalar_unit() {
        assert_eq!(
            super::canvas_text_tchar_units(&[b'A' as u16, 0xd83e, 0xddd9, b'7' as u16]),
            [u32::from(b'A'), 0x1f9d9, u32::from(b'7')],
        );
    }
}
