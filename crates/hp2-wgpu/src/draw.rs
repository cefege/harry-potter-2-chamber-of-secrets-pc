//! First real slice of "wire WgpuDrv.cpp's draw-call stubs to real
//! Rust draw-call batching" (Phase 3's still-open critical-path item
//! -- nothing renders a pixel in production without this). Scope
//! today: a direct, immediate-mode render of `Draw2DLine`-shaped
//! input through the already-ported `simple.wgsl`, into a caller-
//! supplied offscreen `wgpu::Texture`. Deliberately NOT yet the full
//! `DrawBatcher`/ring-buffer/append-only-command-recording
//! architecture those other open todo items describe -- this is the
//! first proof the real chain (vertex buffer, per-DrawID parameters
//! buffer, `FrameUniforms` bind group, pipeline creation, render
//! pass, draw, readback) works end to end on real hardware at all,
//! which that larger architecture needs as its own foundation. Not
//! wired to any FFI call or `WgpuDrv.cpp` override yet.
//!
//! Chosen deliberately independent of the real screen-lock confound
//! this session hit (`WgpuDrv.h`'s own addendum): offscreen render-to-
//! texture-plus-readback needs no live window surface or visible
//! display at all, the same technique this crate's own
//! `postprocess_wgsl_samples_the_top_row_at_ndc_y_plus_one` test
//! already proved works regardless of session-lock state.
//!
//! `simple.wgsl`'s real WGSL source, embedded into the binary via
//! `include_str!` (not the `#[cfg(test)]`-only `shader_source()` disk-
//! read helper elsewhere in this crate, which only resolves on a dev
//! machine with the source tree present) -- the mechanism that
//! helper's own doc comment named as "not written yet". `simple.wgsl`
//! needs no per-build specialization (no `#if`-gated branches at all
//! in its real base path, confirmed by its own header), so a plain
//! `concat!` is enough here; shaders that do need specialization will
//! need a real generation step, not this.
/// Optional image-quality features, read when a pipeline is built (`RenderLoop::set_quality`
/// clears the pipeline caches so a change takes effect).
static ALPHA_TO_COVERAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SMOOTH_LIGHTMAPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets the quality features new pipelines are built with.
pub fn set_quality_flags(alpha_to_coverage: bool, smooth_lightmaps: bool) {
    ALPHA_TO_COVERAGE.store(alpha_to_coverage, std::sync::atomic::Ordering::Relaxed);
    SMOOTH_LIGHTMAPS.store(smooth_lightmaps, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a pipeline uses alpha-to-coverage: only multisampled and unblended (opaque and masked
/// surfaces). Masked edges then become antialiased coverage instead of a hard 50% cut-out.
fn alpha_to_coverage(samples: u32, state: RenderState) -> bool {
    samples > 1 && state.blend.is_none() && ALPHA_TO_COVERAGE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Values for the `override` constants `common.wgsl` declares.
fn quality_constants(alpha_to_coverage: bool) -> [(&'static str, f64); 2] {
    [
        ("ALPHA_TO_COVERAGE", f64::from(u8::from(alpha_to_coverage))),
        (
            "SMOOTH_LIGHTMAPS",
            f64::from(u8::from(SMOOTH_LIGHTMAPS.load(std::sync::atomic::Ordering::Relaxed))),
        ),
    ]
}

const SIMPLE_WGSL_SOURCE: &str =
    concat!(include_str!("shaders/common.wgsl"), include_str!("shaders/simple.wgsl"));

/// Byte-for-byte mirror of `simple.wgsl`'s real `VertexInput`
/// (`@location(0) coords: vec3<f32>, @location(1) draw_id: u32`).
/// `bytemuck::Pod`/`Zeroable`, not a hand-rolled `unsafe` byte
/// reinterpretation (this crate's own `FrameUniforms` doc has the
/// full reasoning for why, caught on review there first).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LineVertex {
    pub coords: [f32; 3],
    pub draw_id: u32,
}

/// Byte-for-byte mirror of `simple.wgsl`'s real `DrawParameters`
/// (`draw_color: vec4<f32>`) -- `vec4<f32>` is already 16-byte
/// aligned, so no explicit padding is needed to satisfy WGSL's
/// uniform-address-space array-element alignment rule (confirmed
/// against the WGSL spec before relying on it, not assumed).
/// `bytemuck::Pod`/`Zeroable`, same reasoning as `LineVertex` above.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DrawParams {
    pub draw_color: [f32; 4],
}

/// Real `simple.wgsl`'s own provisional capacity (`MAX_DRAWS`, that
/// shader's own doc comment on why it is not yet the real per-build
/// value).
#[cfg(not(target_os = "emscripten"))]
pub(crate) const MAX_DRAWS: usize = 256;
// WebGL 2 guarantees 16 KiB per uniform block. The largest draw record is
// 112 bytes, so 128 draws fit while retaining 256-byte window alignment.
#[cfg(target_os = "emscripten")]
pub(crate) const MAX_DRAWS: usize = 128;

fn draw_shader(source: &'static str) -> wgpu::ShaderSource<'static> {
    #[cfg(target_os = "emscripten")]
    let source =
        source.replace("const MAX_DRAWS: u32 = 256u;", &format!("const MAX_DRAWS: u32 = {MAX_DRAWS}u;"));
    wgpu::ShaderSource::Wgsl(source.into())
}

/// Groups `SimpleLinePipeline::render`'s "what to draw" arguments
/// (the actual rendering contract is documented on `render` itself,
/// not repeated here): `device`/`queue`/`&self` stay direct `render`
/// parameters, matching this crate's own established `RenderLoop::
/// set_scene_node(&mut self, device, queue, scene)` shape, while
/// these five are grouped into one struct to keep `render` itself
/// under clippy's `too_many_arguments` limit (an earlier version with
/// all eight as direct parameters tripped it) -- not an arbitrary
/// grouping.
pub struct LineDrawCall<'a> {
    pub frame_uniforms_buffer: &'a wgpu::Buffer,
    pub vertices: &'a [LineVertex],
    pub draw_params: &'a [DrawParams],
    pub target: &'a wgpu::TextureView,
    /// Depth target. The caller clears it to 1.0 before the first draw
    /// of a frame; the pass only loads and stores it.
    pub depth_target: &'a wgpu::TextureView,
    /// The real `wgpu::LoadOp<wgpu::Color>` -- `Clear(color)` to
    /// start a fresh target (this crate's own first offscreen-
    /// readback test still uses this), or `Load` to draw on top of
    /// whatever `target` already contains without erasing it, the
    /// real requirement for drawing a line into the live frame.
    /// Critical correctness note (caught on review before this was
    /// ever wired to a real `RenderLoop`, not after): `Load` alone is
    /// not enough to composite correctly onto `lock_frame`'s own
    /// clear. `lock_frame` only *records* its clear pass into
    /// `InProgressFrame`'s own `CommandEncoder` -- it does not submit
    /// it; only `unlock_frame` does, later. A `Load`-mode draw that
    /// did its own separate `queue.submit` between `lock_frame` and
    /// `unlock_frame` would therefore run on the GPU *before* the
    /// still-unsubmitted clear, which would then wipe it out when
    /// `unlock_frame` finally submits -- every frame would end up
    /// clear-only, a real, serious bug an earlier version of this
    /// doc comment wrongly reasoned around ("wgpu queue submits
    /// execute in submission order... without needing to share the
    /// same `CommandEncoder`" -- false for this specific case, since
    /// the clear is not actually submitted at the point a same-frame
    /// draw call would run). The real fix: a `Load`-mode draw into
    /// the live frame must record into the *same*, still-open
    /// `CommandEncoder` `lock_frame`'s clear pass used, not a fresh
    /// one of its own -- see `SimpleLinePipeline::record` (not
    /// `::render`, which still creates and submits its own encoder,
    /// correct only for a caller -- like this crate's own tests --
    /// that owns the whole encoder lifecycle itself).
    pub load: wgpu::LoadOp<wgpu::Color>,
}

/// Depth format every pipeline in this module attaches.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Creates a `DEPTH_FORMAT` target of `width` x `height` for the color
/// target. The caller clears it; pipelines only load and store it.
pub fn create_depth_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    create_depth_target_with_sampling(device, width, height, false)
}

pub(crate) fn create_depth_target_with_sampling(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    sampleable: bool,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("draw.rs depth target"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | if sampleable { wgpu::TextureUsages::TEXTURE_BINDING } else { wgpu::TextureUsages::empty() },
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

// PolyFlags and LINE_* bits from Engine/Inc/UnObj.h and UnRender.h.
const PF_INVISIBLE: u32 = 0x0000_0001;
const PF_TRANSLUCENT: u32 = 0x0000_0004;
const PF_MODULATED: u32 = 0x0000_0040;
const PF_LUMOS_AFFECTED: u32 = 0x0080_0040;
const PF_HIGHLIGHTED: u32 = 0x1000_0000;
const PF_OCCLUDE: u32 = 0x8000_0000;
const LINE_DEPTH_CUED: u32 = 0x0000_0002;
/// `LINE_Transparent` (`UnRender.h`'s `ELineFlags`, value 1). Only
/// `EndFlash`'s own quad passes it; `for_line_flags` ignores it because
/// the blend is the fixed `PF_Highlighted` either way.
pub(crate) const LINE_TRANSPARENT: u32 = 0x0000_0001;

/// Per-draw blend, color-mask and depth state (XOpenGL `SetBlend` and
/// `SetDepth`). Each distinct value needs its own pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RenderState {
    /// `None` is opaque replace.
    pub blend: Option<wgpu::BlendState>,
    pub color_write: bool,
    pub depth_write: bool,
    pub depth_compare: wgpu::CompareFunction,
}

impl RenderState {
    /// Opaque replace, depth tested and written.
    pub const OPAQUE: Self = Self {
        blend: None,
        color_write: true,
        depth_write: true,
        depth_compare: wgpu::CompareFunction::LessEqual,
    };

    /// State for a surface or tile from its `PolyFlags`.
    /// `remove_occlude_if_solid` is set by tile draws only.
    pub fn for_poly_flags(poly_flags: u32, remove_occlude_if_solid: bool) -> Self {
        let mut flags = poly_flags;
        if flags & (PF_TRANSLUCENT | PF_MODULATED | PF_HIGHLIGHTED) == 0 {
            flags |= PF_OCCLUDE;
        } else if remove_occlude_if_solid {
            flags &= !PF_OCCLUDE;
        }
        Self {
            blend: blend_for_poly_flags(flags),
            color_write: flags & PF_INVISIBLE == 0,
            depth_write: flags & PF_OCCLUDE != 0,
            depth_compare: wgpu::CompareFunction::LessEqual,
        }
    }

    /// State for a line from its `LINE_*` flags. Lines always blend as
    /// `PF_Highlighted`; only `LINE_DepthCued` lines test and write depth.
    pub fn for_line_flags(line_flags: u32) -> Self {
        let depth_cued = line_flags & LINE_DEPTH_CUED != 0;
        Self {
            blend: blend_for_poly_flags(PF_HIGHLIGHTED),
            color_write: true,
            depth_write: depth_cued,
            depth_compare: if depth_cued {
                wgpu::CompareFunction::LessEqual
            } else {
                wgpu::CompareFunction::Always
            },
        }
    }

    /// Color target for a pipeline that renders into `format`.
    pub fn color_target(self, format: wgpu::TextureFormat) -> wgpu::ColorTargetState {
        wgpu::ColorTargetState {
            format,
            blend: self.blend,
            write_mask: if self.color_write { wgpu::ColorWrites::ALL } else { wgpu::ColorWrites::empty() },
        }
    }

    /// Depth state over `DEPTH_FORMAT`, with default stencil and bias.
    pub fn depth_stencil(self) -> wgpu::DepthStencilState {
        wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(self.depth_write),
            depth_compare: Some(self.depth_compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }
    }
}

/// Depth load op paired with a pass's color `load`: a pass that clears
/// its color target starts a fresh frame, so it clears depth to 1.0 too
/// (XOpenGL clears both together, XOpenGL.cpp:2544-2546); any other
/// pass keeps the depth already drawn.
fn depth_load_for(load: wgpu::LoadOp<wgpu::Color>) -> wgpu::LoadOp<f32> {
    match load {
        wgpu::LoadOp::Clear(_) => wgpu::LoadOp::Clear(1.0),
        _ => wgpu::LoadOp::Load,
    }
}

/// Blend state for `poly_flags`, first match wins (XOpenGL `SetBlend`).
/// `None` is opaque replace.
fn blend_for_poly_flags(poly_flags: u32) -> Option<wgpu::BlendState> {
    use wgpu::BlendFactor as F;
    let (src, dst) = if poly_flags & PF_LUMOS_AFFECTED == PF_LUMOS_AFFECTED {
        (F::OneMinusSrcAlpha, F::SrcAlpha)
    } else if poly_flags & PF_INVISIBLE != 0 {
        (F::Zero, F::One)
    } else if poly_flags & PF_HIGHLIGHTED != 0 {
        let src = if poly_flags & PF_TRANSLUCENT != 0 { F::SrcAlpha } else { F::One };
        (src, F::OneMinusSrcAlpha)
    } else if poly_flags & PF_TRANSLUCENT != 0 {
        (F::One, F::OneMinusSrc)
    } else if poly_flags & PF_MODULATED != 0 {
        (F::Dst, F::Src)
    } else {
        return None;
    };
    Some(wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: src,
            dst_factor: dst,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: alpha_factor(src),
            dst_factor: alpha_factor(dst),
            operation: wgpu::BlendOperation::Add,
        },
    })
}

/// Alpha-channel factor matching a color factor. GL applies the same
/// blend function to alpha; wgpu needs the alpha factor spelled out.
fn alpha_factor(factor: wgpu::BlendFactor) -> wgpu::BlendFactor {
    use wgpu::BlendFactor as F;
    match factor {
        F::Src => F::SrcAlpha,
        F::OneMinusSrc => F::OneMinusSrcAlpha,
        F::Dst => F::DstAlpha,
        F::OneMinusDst => F::OneMinusDstAlpha,
        other => other,
    }
}

/// `tile.wgsl`'s real WGSL source, embedded the same way `simple.wgsl`
/// is (`SIMPLE_WGSL_SOURCE`'s own doc has the full reasoning).
const TILE_WGSL_SOURCE: &str =
    concat!(include_str!("shaders/common.wgsl"), include_str!("shaders/tile.wgsl"));

/// `gouraud.wgsl`'s real WGSL source, embedded the same way `simple.
/// wgsl`/`tile.wgsl` are (`SIMPLE_WGSL_SOURCE`'s own doc has the full
/// reasoning).
const GOURAUD_WGSL_SOURCE: &str =
    concat!(include_str!("shaders/common.wgsl"), include_str!("shaders/gouraud.wgsl"));

/// `complex.wgsl`'s real WGSL source, embedded the same way `simple.
/// wgsl`/`tile.wgsl`/`gouraud.wgsl` are.
const COMPLEX_WGSL_SOURCE: &str =
    concat!(include_str!("shaders/common.wgsl"), include_str!("shaders/complex.wgsl"));

/// Real `PostProcessProgram` counterpart (`DrawPostProcess.cpp`): the
/// final present blit. Copies `source` over all of `target` with gamma
/// correction, with no depth test and no blending. Draws a fullscreen
/// triangle strip from the vertex index, so it binds no vertex buffer.
const POST_PROCESS_WGSL_SOURCE: &str =
    concat!(include_str!("shaders/common.wgsl"), include_str!("shaders/postprocess.wgsl"));

/// WGSL for one feature combination. Ambient occlusion binds the world depth
/// (single or multisampled); without it the depth binding is absent.
pub(crate) fn world_post_source(post: WorldPost, depth_samples: u32) -> String {
    let ao = if post.ambient_occlusion {
        let depth = if depth_samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" };
        include_str!("shaders/world_post_ao.wgsl").replace("DEPTH_TEXTURE", depth)
    } else {
        "fn ambient_occlusion(uv: vec2f) -> f32 { return 1.0; }\n".to_owned()
    };
    format!(
        "const BLOOM: bool = {};\nconst BLOOM_STRENGTH: f32 = {}.0 / 100.0;\nconst BLOOM_FULL: bool = {};\nconst AMBIENT_OCCLUSION: bool = {};\nconst COLOR_GRADING: bool = {};\nconst SHARPEN: bool = {};\nconst FXAA: bool = {};\n{}\n{}",
        post.bloom,
        post.bloom_strength.min(100),
        post.bloom_strength >= 100,
        post.ambient_occlusion,
        post.color_grading,
        post.sharpen,
        post.fxaa,
        include_str!("shaders/world_post.wgsl"),
        ao,
    )
}

/// One real, lazily-built `simple.wgsl` pipeline plus the two bind-
/// group layouts `layout: None` derives for it from the shader's own
/// `@group(0)`/`@group(1)` declarations -- kept so a real caller can
/// build matching bind groups without re-deriving the layout by hand
/// (wgpu's own `get_bind_group_layout` is the only way to retrieve a
/// derived layout after the fact).
pub struct SimpleLinePipeline {
    pipeline: wgpu::RenderPipeline,
    frame_uniforms_layout: wgpu::BindGroupLayout,
    draw_params_layout: wgpu::BindGroupLayout,
}

/// Real `DrawSimpleTriangleProgram`'s own Rust counterpart --
/// confirmed (`XOpenGL.h:1900-1913`) to be a second, distinct real
/// instantiation of the exact same `ShaderProgramImpl<DrawSimpleVertex,
/// DrawSimpleParameters>` template `DrawSimpleLineProgram`
/// (`SimpleLinePipeline`'s own real counterpart) is, bound as `Simple_
/// Triangle_Prog` instead of `Simple_Line_Prog` -- the real vertex/
/// fragment GLSL source is identical between the two, only the real
/// `DrawMode`/topology differs (`GL_TRIANGLES` vs `GL_LINES`,
/// confirmed by reading both `ActivateShader`/`CreateInputLayout`
/// overrides, `DrawSimple.cpp:290-348`). This port keeps that same
/// real one-template-two-instances shape as two separate Rust
/// structs (not one parameterized by topology) rather than collapsing
/// them -- `simple.wgsl`/`LineVertex`/`DrawParams`/`LineDrawCall` are
/// all directly reused unchanged, only `new`'s own `primitive.topology`
/// and `record`'s own vertex-count assert differ from
/// `SimpleLinePipeline`'s. Its real production callers are `Draw2DPoint`
/// (`DrawSimple.cpp:154-205`) and `EndFlash`'s own flash-overlay quad
/// (`DrawSimple.cpp:207-256`, via `queue_end_flash`), both through the
/// `Points` batch payload. The color target takes `state.blend`, so the
/// `PF_Highlighted` blend `EndFlash` needs is honored.
pub struct SimpleTrianglePipeline {
    pipeline: wgpu::RenderPipeline,
    frame_uniforms_layout: wgpu::BindGroupLayout,
    draw_params_layout: wgpu::BindGroupLayout,
}

/// One real, lazily-built `tile.wgsl` pipeline plus the three bind-
/// group layouts `layout: None` derives for it (`@group(0)` frame
/// uniforms, `@group(1)` draw params, `@group(2)` diffuse texture/
/// sampler), same reasoning as `SimpleLinePipeline`.
///
/// Built for one `RenderState`; the caller keys its cache on it.
pub struct TilePipeline {
    pipeline: wgpu::RenderPipeline,
    frame_uniforms_layout: wgpu::BindGroupLayout,
    draw_params_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
}

/// One real, lazily-built `gouraud.wgsl` pipeline plus its three
/// bind-group layouts (`@group(0)` frame uniforms, `@group(1)` draw
/// params, `@group(2)` diffuse texture/sampler). Built for one
/// `RenderState`; the caller keys its cache on it.
pub struct GouraudPipeline {
    pipeline: wgpu::RenderPipeline,
    frame_uniforms_layout: wgpu::BindGroupLayout,
    draw_params_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
}

/// One real, lazily-built `complex.wgsl` pipeline plus its three
/// bind-group layouts (`@group(0)` frame uniforms, `@group(1)` draw
/// params, `@group(2)` the six real texture/sampler bindings). Built
/// for one `RenderState`; the caller keys its cache on it.
pub struct ComplexPipeline {
    pipeline: wgpu::RenderPipeline,
    frame_uniforms_layout: wgpu::BindGroupLayout,
    draw_params_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
}

mod arena;
mod complex;
mod gouraud;
mod post;
mod quads;
mod simple;
mod tile;

pub use arena::DrawArena;
pub use complex::{ComplexDrawCall, ComplexDrawParams, ComplexVertex, ComplexVertexInput};
pub use gouraud::{GouraudDrawCall, GouraudDrawParams, GouraudVertex, GouraudVertexInput};
pub(crate) use post::WorldPostPipeline;
pub use post::{PostProcessPipeline, WorldPost};
pub use quads::{
    PointQuadCorners, PointQuadRequest, TileQuadCorners, TileQuadRequest, compute_complex_diffuse_info,
    compute_tile_draw_color, compute_tile_draw_flags, flash_quad_corners, point_quad_corners,
    resolve_texture_alpha, tile_quad_corners,
};
pub use tile::{TileDrawCall, TileDrawParams, TileVertex};
// @@WIDEN-USES@@

#[cfg(test)]
mod tests;
