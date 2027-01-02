//! `FrameUniforms` and `SceneFrame`: the per-scene projection and view matrices
//! derived from the engine's frame state.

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
pub(crate) const Z_FAR_NORMAL: f32 = 65336.0;
pub(crate) const Z_FAR_WIREFRAME: f32 = 131072.0;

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
pub(crate) fn scene_rfx2_rfy2(scene: &SceneFrame) -> (f32, f32) {
    let aspect = scene.fy / scene.fx;
    let r_proj_z = if scene.is_ortho {
        (scene.viewport_fov_angle * std::f32::consts::PI / 360.0).tan()
    } else {
        (scene.effective_fov_angle * std::f32::consts::PI / 360.0).tan()
    };
    (2.0 * r_proj_z / scene.fx, 2.0 * r_proj_z * aspect / scene.fy)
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
pub fn draw_2d_line_screen_to_coords(scene: &SceneFrame, fx2: f32, fy2: f32, p: [f32; 3]) -> [f32; 3] {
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
pub(crate) fn resolve_point_z(is_ortho: bool, z: f32) -> f32 {
    if is_ortho {
        1.0
    } else if z < 0.0 {
        -z
    } else {
        z
    }
}
