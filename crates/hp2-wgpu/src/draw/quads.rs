//! Point, flash and tile quad geometry, and tile/complex-surface draw flags and colours.

/// Groups `point_quad_corners`' real inputs, same clippy reasoning as
/// `draw::TileQuadRequest`. `rfx2`/`rfy2`/`fx2`/`fy2`/`z` are the same
/// real per-segment/per-call values `tile_quad_corners`/`draw_2d_line_
/// screen_to_coords` already take; `x1`/`y1`/`x2`/`y2` are `Draw2DPoint`'s
/// own real `FLOAT` parameters, unchanged (`z` is passed *after*
/// `resolve_point_z`'s own real adjustment has already been applied --
/// that function's own doc in `lib.rs` has the real citation for why,
/// not duplicated here).
pub struct PointQuadRequest {
    pub rfx2: f32,
    pub rfy2: f32,
    pub fx2: f32,
    pub fy2: f32,
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub z: f32,
}

/// The four real corners `Draw2DPoint`'s own real six-vertex quad
/// (`DrawSimple.cpp:187-198`) is built from, deduplicated the same
/// way `draw::TileQuadCorners` already is (`Out[0]`/`Out[3]` share
/// `top_left`, `Out[2]`/`Out[4]` share `bottom_right`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointQuadCorners {
    pub top_left: [f32; 3],
    pub top_right: [f32; 3],
    pub bottom_right: [f32; 3],
    pub bottom_left: [f32; 3],
}

/// Real `Draw2DPoint`'s own per-corner formula (`DrawSimple.cpp:
/// 187-198`): `Coords = (RFX2 * Z * (X1 - Frame->FX2 - 0.5f), RFY2 *
/// Z * (Y1 - Frame->FY2 - 0.5f), Z)` for the top-left corner, `X2 +
/// 0.5f`/`Y2 + 0.5f` for the right/bottom edges -- the real `±0.5`
/// pixel inset/expansion past `X1`/`X2`/`Y1`/`Y2` themselves (not
/// present in `Draw2DLine`'s own formula at all), confirmed by direct
/// re-read, not assumed from `tile_quad_corners`'s own superficially
/// similar shape: a degenerate `X1==X2, Y1==Y2` point still produces
/// a real, visible 1x1-pixel-ish quad because of this offset, not a
/// zero-area one.
pub fn point_quad_corners(request: PointQuadRequest) -> PointQuadCorners {
    let PointQuadRequest { rfx2, rfy2, fx2, fy2, x1, y1, x2, y2, z } = request;
    let coord = |px: f32, py: f32| [rfx2 * z * (px - fx2), rfy2 * z * (py - fy2), z];
    PointQuadCorners {
        top_left: coord(x1 - 0.5, y1 - 0.5),
        top_right: coord(x2 + 0.5, y1 - 0.5),
        bottom_right: coord(x2 + 0.5, y2 + 0.5),
        bottom_left: coord(x1 - 0.5, y2 + 0.5),
    }
}

/// Full-viewport quad for `UXOpenGLRenderDevice::EndFlash`
/// (`ThirdParty/XOpenGLDrv/Src/DrawSimple.cpp:207-256`). Corners are
/// `(rfx2 * (±size_x / 2), rfy2 * (±size_y / 2), 1)`, which is `±RProjZ`
/// in the same units `point_quad_corners` uses for its screen edges, so
/// the quad covers the viewport exactly. `z` is the literal `1.0` that
/// XOpenGL passes, not `resolve_point_z`'s adjusted value. Corner order
/// matches `PointQuadCorners` (`top_left` `(-,-)`, `top_right` `(+,-)`,
/// `bottom_right` `(+,+)`, `bottom_left` `(-,+)`).
pub fn flash_quad_corners(rfx2: f32, rfy2: f32, size_x: f32, size_y: f32) -> PointQuadCorners {
    let half_x = size_x / 2.0;
    let half_y = size_y / 2.0;
    let coord = |sx: f32, sy: f32| [rfx2 * sx * half_x, rfy2 * sy * half_y, 1.0];
    PointQuadCorners {
        top_left: coord(-1.0, -1.0),
        top_right: coord(1.0, -1.0),
        bottom_right: coord(1.0, 1.0),
        bottom_left: coord(-1.0, 1.0),
    }
}

/// Real `GetPolyFlagsAndDrawFlags`'s own core `PolyFlags` ->
/// `DrawFlags` translation (`SetTexture.cpp:578-617`), the part that
/// determines actual shader behavior -- not its `CachedPolyFlags`
/// memoization (a GL-call-avoidance optimization, not a behavior
/// difference: this function is pure and cheap, nothing here needs
/// caching) nor its `PolyFlags` mutation for `PF_Occlude` (that feeds
/// `SetBlend`'s own real blend-state selection, a separate, still-
/// unbuilt axis -- see `TilePipeline`'s own doc). Also skips `DF_
/// DiffuseTexture`, which `SubmitTileBatch` ORs in itself right after
/// calling the real function this ports, not something `GetPolyFlags
/// AndDrawFlags` sets -- a `queue_tile`/`queue_triangles` wiring-time
/// responsibility, not this pure function's. The real function's own
/// `RemoveOccludeIfSolid` third parameter (`SetTexture.cpp:578`) only
/// ever affects the *returned* `PolyFlags`' own `PF_Occlude` bit (fed
/// to `SetBlend`'s own real blend-state selection, the same separate,
/// still-unbuilt axis above) -- it has no effect on `DrawFlags`
/// itself (confirmed: `PF_Occlude` is not part of `RelevantPolyFlags`,
/// the mask `DrawFlags`' own if-chain is built from), so this one
/// function is the real, byte-identical translation for *both* real
/// call sites regardless of their own different third-argument value
/// -- `SubmitTileBatch`'s `GetPolyFlagsAndDrawFlags(PolyFlags,
/// DrawFlags, 1)` and `PrepareGouraudCall`'s `GetPolyFlagsAndDrawFlags
/// (PolyFlags, DrawFlags, 0)` (`DrawGouraud.cpp:74`) alike -- not a
/// coincidence, confirmed by direct re-read of the real function
/// before reusing it for a second caller, not assumed from the name.
///
/// The one real behavior difference from a naive flag-for-flag
/// mapping: `PF_RenderFog` is first cleared from a local copy of
/// `poly_flags` whenever `(PolyFlags & (PF_RenderFog |
/// PF_Translucent)) != PF_RenderFog` -- true in every case except
/// "`PF_RenderFog` set, `PF_Translucent` not set" (verified by hand
/// truth table over all four combinations before relying on it, not
/// just read off the condition's own English-sounding shape, which
/// is easy to misread backwards -- an earlier version of this exact
/// doc comment did). So `DF_RenderFog` only ever comes out set when
/// `PF_RenderFog` is present *without* `PF_Translucent`; it is
/// cleared (not set) when neither is present, when only
/// `PF_Translucent` is present, and -- the least obvious case --
/// even when *both* are present together.
pub fn compute_tile_draw_flags(poly_flags: u32) -> u32 {
    const PF_MASKED: u32 = 0x0000_0002;
    const PF_TRANSLUCENT: u32 = 0x0000_0004;
    const PF_ENVIRONMENT: u32 = 0x0000_0010;
    const PF_MODULATED: u32 = 0x0000_0040;
    const PF_HIGHLIGHTED: u32 = 0x1000_0000;
    const PF_RENDER_FOG: u32 = 0x4000_0000;

    const DF_MASKED: u32 = 0x0100;
    const DF_MODULATED: u32 = 0x0400;
    const DF_TRANSLUCENT: u32 = 0x0800;
    const DF_ENVIRONMENT: u32 = 0x1000;
    const DF_RENDER_FOG: u32 = 0x2000;
    const DF_ALPHA_BLENDED: u32 = 0x4000;

    let mut poly_flags = poly_flags;
    if (poly_flags & (PF_RENDER_FOG | PF_TRANSLUCENT)) != PF_RENDER_FOG {
        poly_flags &= !PF_RENDER_FOG;
    }

    let mut draw_flags = 0u32;
    if poly_flags & PF_MODULATED != 0 {
        draw_flags |= DF_MODULATED;
    }
    if poly_flags & PF_RENDER_FOG != 0 {
        draw_flags |= DF_RENDER_FOG;
    }
    if poly_flags & PF_MASKED != 0 {
        draw_flags |= DF_MASKED;
    }
    if poly_flags & PF_HIGHLIGHTED != 0 {
        draw_flags |= DF_ALPHA_BLENDED;
    }
    if poly_flags & PF_TRANSLUCENT != 0 {
        draw_flags |= DF_TRANSLUCENT;
    }
    if poly_flags & PF_ENVIRONMENT != 0 {
        draw_flags |= DF_ENVIRONMENT;
    }
    draw_flags
}

/// The real `Info.Texture && Info.Texture->Alpha > 0.f ? Info.Texture
/// ->Alpha : 1.0f` resolution, factored out so `compute_tile_draw_
/// color`'s own `PF_Modulated`-then-unconditional-override sequence
/// and `queue_triangles`' own real `PrepareGouraudCall:166` (`const
/// FLOAT TextureAlpha = (Info.Texture && Info.Texture->Alpha > 0.f) ?
/// Info.Texture->Alpha : 1.f;` -- the identical real formula, a
/// second real call site, not a coincidence) both call the one real
/// formula instead of each re-deriving it.
pub fn resolve_texture_alpha(texture_alpha: Option<f32>) -> f32 {
    match texture_alpha {
        Some(alpha) if alpha > 0.0 => alpha,
        _ => 1.0,
    }
}

/// `DrawTile`'s own real pre-`SubmitTileBatch` color adjustment
/// (`DrawTile.cpp:33-43`, read in full, not just the `PF_Modulated`
/// branch alone): `PF_Modulated` forces the whole color -- including
/// alpha -- to opaque white first; then, unconditionally (a separate
/// `if`/`else` immediately after, not an `else if` chained onto the
/// `PF_Modulated` check above it), `Info.Texture->Alpha` overwrites
/// alpha again when the real texture object exists and that alpha is
/// strictly `> 0.f`, falling back to `1.0` otherwise (`resolve_
/// texture_alpha`'s own doc has the real shared-formula citation).
/// The two checks are independent, not mutually exclusive: a
/// `PF_Modulated` tile whose texture has a real positive `Alpha` ends
/// up with RGB forced to `1.0` but alpha taken from the texture, not
/// `1.0` -- confirmed by reading both branches in sequence, this
/// function's own tests exercise exactly that combination, not just
/// each flag alone. `texture_alpha` is `None` for the real `!Info.
/// Texture` case (a real `FTextureInfo` can genuinely have a null
/// `Texture` pointer -- the real source's own `&&` short-circuit),
/// `Some(Info.Texture->Alpha)` otherwise.
pub fn compute_tile_draw_color(color: [f32; 4], poly_flags: u32, texture_alpha: Option<f32>) -> [f32; 4] {
    const PF_MODULATED: u32 = 0x0000_0040;
    let mut color = color;
    if poly_flags & PF_MODULATED != 0 {
        color = [1.0, 1.0, 1.0, 1.0];
    }
    color[3] = resolve_texture_alpha(texture_alpha);
    color
}

/// Real `DrawComplexSurface`/`SetTextureHelper`'s own `DiffuseInfo`
/// computation (`DrawComplex.cpp:39,168-172`, both read together: the
/// helper's own `TextureInfo` write only happens when the caller
/// passes a non-null pointer, which `DrawComplexSurface` itself only
/// does when `Surface.Texture->Texture` is non-null, confirmed by
/// direct re-read of the real ternary at the call site, not assumed
/// from the helper's own body in isolation). Real shape, confirmed
/// genuinely different from `compute_tile_draw_color`'s/`PrepareGouraudCall`'s
/// own `TextureAlpha` formula in two ways, not assumed parallel:
/// `.x`(diffuse)/`.z`(alpha) each use a real `> 0.f` *value* check
/// (`resolve_texture_alpha`'s own formula, reused twice here) even
/// when the real texture object is non-null, and the real null-
/// texture fallback is `(1.0, 0.0, 0.0, cAlpha/255.0)` -- diffuse
/// defaults to `1.0` but alpha(`.z`) defaults to `0.0`, not a uniform
/// `1.0` fallback the way `compute_tile_draw_color`'s own `Option`
/// shape might suggest by surface analogy alone. `.y` (Specular) is
/// always `Info.Texture->Specular` directly, no `>0.f` check at all
/// (confirmed: the real source has no ternary for it) -- `0.0` only
/// in the real null-texture fallback. `.w` is always `cAlpha as f32 /
/// 255.0` regardless of which branch -- the real source's own
/// `DrawComplex.cpp:172`'s unconditional post-helper overwrite
/// (replacing whatever `TEXTURE_SCALE_NAME` the helper itself might
/// have written for the macro-texture-only case, not read anywhere in
/// this crate's own ported `complex.wgsl` fragment shader scope
/// either way). `texture` is `Some((Diffuse, Specular, Alpha))` when
/// `Surface.Texture->Texture` is real and non-null, `None` otherwise
/// -- one combined real null check drives all three real fields'
/// fallback together, not three independent `Option`s the way
/// `TileDrawRequest`'s own unrelated fields are.
pub fn compute_complex_diffuse_info(texture: Option<(f32, f32, f32)>, c_alpha: u8) -> [f32; 4] {
    let alpha_field = c_alpha as f32 / 255.0;
    match texture {
        Some((diffuse, specular, alpha)) => {
            [resolve_texture_alpha(Some(diffuse)), specular, resolve_texture_alpha(Some(alpha)), alpha_field]
        }
        None => [1.0, 0.0, 0.0, alpha_field],
    }
}

/// Groups `tile_quad_corners`' real inputs (clippy's
/// `too_many_arguments` -- fifteen real `f32` values, same reasoning
/// as `LineDrawCall`/`TileDrawCall` above). `rfx2`/`rfy2`/`fx2`/`fy2`
/// are the same real per-segment/per-call values `draw_2d_line_
/// screen_to_coords` takes in `hp2-wgpu`'s own `lib.rs` (that
/// function's own doc has the full real citation for both); `x`/`y`/
/// `xl`/`yl`/`u`/`v`/`ul`/`vl`/`z` are `DrawTile`'s own real `FLOAT`
/// parameters, unchanged; `u_mult`/`v_mult` are `texture_uv_mult`'s
/// own real per-bind output (`texture.rs`'s own doc has the full
/// reasoning for why this function takes them as already-computed,
/// rather than recomputing them itself from `UScale`/`VScale`/
/// `USize`/`VSize` -- those four belong to the real `FTextureInfo`/
/// `CachedTexture`, not to this pure screen-space quad geometry
/// function).
pub struct TileQuadRequest {
    pub rfx2: f32,
    pub rfy2: f32,
    pub fx2: f32,
    pub fy2: f32,
    pub x: f32,
    pub y: f32,
    pub xl: f32,
    pub yl: f32,
    pub u: f32,
    pub v: f32,
    pub ul: f32,
    pub vl: f32,
    pub z: f32,
    pub u_mult: f32,
    pub v_mult: f32,
}

/// The four distinct real corners `SubmitTileBatch`'s own ES-path
/// six-vertex quad (`DrawTile.cpp:213-245`) is built from -- `Out[0]`/
/// `Out[3]` share `top_left`, `Out[2]`/`Out[4]` share `bottom_right`,
/// so only four, not six, real `(Coords, TexCoords)` pairs are
/// distinct. `unlock_frame`'s own flush (`hp2-wgpu`'s `lib.rs`)
/// expands these into the real six-vertex, two-triangle
/// `TriangleList` layout with a real per-chunk `DrawID` stamped in at
/// that point -- not here, matching `QueuedLine`'s own established
/// pattern of carrying no `DrawID` until flush time (this struct's
/// own doc intentionally does not duplicate that reasoning, see
/// `QueuedLine`'s doc in `lib.rs`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileQuadCorners {
    pub top_left: ([f32; 3], [f32; 2]),
    pub top_right: ([f32; 3], [f32; 2]),
    pub bottom_right: ([f32; 3], [f32; 2]),
    pub bottom_left: ([f32; 3], [f32; 2]),
}

/// Real `SubmitTileBatch`'s own ES-path per-corner formula
/// (`DrawTile.cpp:219-241`): `Coords = (RFX2 * Z * (X - Frame->FX2),
/// RFY2 * Z * (Y - Frame->FY2), Z)` for the left edge (`X`) / top
/// edge (`Y`), `X + XL` / `Y + YL` for the right/bottom edges;
/// `TexCoords = (U * UMult, V * VMult)` for the top/left UV, `(U +
/// UL) * UMult` / `(V + VL) * VMult` for the right/bottom UV --
/// exactly `draw_2d_line_screen_to_coords`'s own `RFX2 * Z * (coord -
/// FX2)` transform (`DrawSimple.cpp:80,82`), applied to a quad's four
/// corners instead of a line's two endpoints; the real source applies
/// the identical screen-to-clip formula to both call shapes.
pub fn tile_quad_corners(request: TileQuadRequest) -> TileQuadCorners {
    let TileQuadRequest { rfx2, rfy2, fx2, fy2, x, y, xl, yl, u, v, ul, vl, z, u_mult, v_mult } = request;
    let coord = |px: f32, py: f32| [rfx2 * z * (px - fx2), rfy2 * z * (py - fy2), z];
    let tex = |pu: f32, pv: f32| [pu * u_mult, pv * v_mult];
    TileQuadCorners {
        top_left: (coord(x, y), tex(u, v)),
        top_right: (coord(x + xl, y), tex(u + ul, v)),
        bottom_right: (coord(x + xl, y + yl), tex(u + ul, v + vl)),
        bottom_left: (coord(x, y + yl), tex(u, v + vl)),
    }
}
