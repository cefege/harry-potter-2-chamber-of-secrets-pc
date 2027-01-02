//! `RenderLoop` draw queueing and batching (lines, tiles, points, triangles,
//! complex surfaces), texture cache uploads and per-scene frame uniforms.

use super::*;

impl RenderLoop {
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
            Some(Batch { segment: last_segment, state: last_state, payload: BatchPayload::Lines(lines) })
                if *last_segment == segment && *last_state == state =>
            {
                lines.push(line);
            }
            _ => {
                self.batches.push(Batch { segment, state, payload: BatchPayload::Lines(vec![line]) });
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
        let (u_mult, v_mult) =
            texture::texture_uv_mult(request.u_scale, request.v_scale, cached.width, cached.height);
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
            }) if *last_segment == segment && *last_state == state && *cache_id == request.cache_id => {
                entries.push(tile);
            }
            _ => {
                self.batches.push(Batch {
                    segment,
                    state,
                    payload: BatchPayload::Tiles { cache_id: request.cache_id, entries: vec![tile] },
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
        let corners =
            draw::point_quad_corners(draw::PointQuadRequest { rfx2, rfy2, fx2, fy2, x1, y1, x2, y2, z });
        let point = QueuedPoint { corners, color: [color[0], color[1], color[2], 1.0] };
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
                self.batches.push(Batch { segment, state, payload: BatchPayload::Points(vec![point]) });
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
    pub fn queue_triangles(&mut self, request: TrianglesDrawRequest, vertices: &[draw::GouraudVertexInput]) {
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
        let (u_mult, v_mult) =
            texture::texture_uv_mult(request.u_scale, request.v_scale, cached.width, cached.height);
        let texture_alpha = draw::resolve_texture_alpha(request.texture_alpha);
        let mesh = QueuedTriangleMesh {
            vertices: vertices.to_vec(),
            diffuse_info: [u_mult, v_mult, request.diffuse.unwrap_or(1.0), texture_alpha],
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
            }) if *last_segment == segment && *last_state == state && *cache_id == request.cache_id => {
                meshes.push(mesh);
            }
            _ => {
                self.batches.push(Batch {
                    segment,
                    state,
                    payload: BatchPayload::Triangles { cache_id: request.cache_id, meshes: vec![mesh] },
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
                    let (u_mult, v_mult) =
                        texture::texture_uv_mult(layer.u_scale, layer.v_scale, cached.width, cached.height);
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
                    let (u_mult, v_mult) =
                        texture::texture_uv_mult(layer.u_scale, layer.v_scale, cached.width, cached.height);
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
            diffuse_info: draw::compute_complex_diffuse_info(request.texture_fields, request.c_alpha),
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
    pub(crate) fn flush_pending_batches(&mut self, created: &CreatedDevice, reason: &str) {
        if self.batches.is_empty() && self.encoded_texture_reads.is_empty() {
            return;
        }
        let Some(mut frame) = self.in_progress.take() else {
            return;
        };
        let batches = std::mem::take(&mut self.batches);
        dispatch_batches(created, self, &mut frame, batches, false);
        let fresh_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("hp2-wgpu mid-frame flush encoder"),
        });
        let finished_encoder = std::mem::replace(&mut frame.encoder, fresh_encoder);
        if let Some(sample) = frame.gpu_sample.as_mut() {
            sample.flushes += 1;
        }
        created.queue.submit(std::iter::once(finished_encoder.finish()));
        if let Some(trace) = self.texture_trace.as_mut()
            && trace.frame >= trace.start_frame
            && trace.emitted < 4096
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
            self.batches
                .iter()
                .flat_map(|batch| batch.payload.texture_reads())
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
                eprintln!(
                    "<HP2_TEXTURE> frame={} update={} cache_id={:#x} resident={} format={} size={}x{} bytes={} input_fnv64={:016x} pending_roles={:#x} encoded_roles={:#x} dirty_reason=not_exposed reason={}",
                    trace.frame,
                    trace.updates,
                    cache_id,
                    resident,
                    format,
                    width,
                    height,
                    bytes,
                    fingerprint(),
                    pending,
                    encoded,
                    if flush { "prior-reader" } else { "no-prior-reader" }
                );
                if trace.input_frame == Some(trace.frame) {
                    eprintln!(
                        "<HP2_TEXTURE_INPUT> frame={} update={} cache_id={:#x} format={} size={}x{} bytes={} hex={}",
                        trace.frame,
                        trace.updates,
                        cache_id,
                        format,
                        width,
                        height,
                        bytes,
                        input_hex()
                    );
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
        self.prepare_texture_overwrite(
            created,
            cache_id,
            width,
            height,
            rgba8_bytes.len(),
            "rgba8",
            || texture_input_fingerprint([rgba8_bytes]),
            || texture_input_hex([rgba8_bytes]),
        );
        let started = cold_trace::start();
        self.texture_cache.upload_rgba8(created, cache_id, width, height, rgba8_bytes, options);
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
        let bytes =
            if self.texture_trace.is_some() { mips.iter().map(|mip| mip.data.len()).sum() } else { 0 };
        self.prepare_texture_overwrite(
            created,
            cache_id,
            width,
            height,
            bytes,
            "bc1",
            || texture_input_fingerprint(mips.iter().map(|mip| mip.data)),
            || texture_input_hex(mips.iter().map(|mip| mip.data)),
        );
        let started = cold_trace::start();
        let uploaded =
            self.texture_cache.upload_compressed(created, cache_id, width, height, mips, options).is_some();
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
    pub fn set_scene_node(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &SceneFrame) {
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
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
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
