//! `CorePolicy` scene fields, draw counts, vertex assembly, surface and
//! material state and geometry submission.

use super::*;

#[cfg(feature = "renderer-wgpu")]
impl CorePolicy<'_> {
    pub(super) fn scene_fields(&self) -> RuntimeResult<()> {
        let frame = self.call.borrow().frame;
        if frame.is_null() {
            return Err(RuntimeError::new("Canonical SetSceneNode has no FSceneNode"));
        }
        let (vp, fx, fy, effective, coords, uncoords) = unsafe {
            (
                (*frame).viewport.cast::<UViewport>(),
                (*frame).fx,
                (*frame).fy,
                (*frame).effective_fov_angle,
                (*frame).coords,
                (*frame).uncoords,
            )
        };
        if vp.is_null() {
            return Err(RuntimeError::new("Canonical FSceneNode has no viewport"));
        }
        let actor = unsafe { (*vp).actor.cast::<hp2_abi::engine::generated::APlayerPawn>() };
        if actor.is_null() {
            return Err(RuntimeError::new("Canonical scene viewport has no player pawn"));
        }
        let rend_map = unsafe { (*actor).rend_map };
        let scene = hp2_wgpu::SceneFrame {
            coords_origin: [coords.origin.x, coords.origin.y, coords.origin.z],
            coords_x_axis: [coords.x_axis.x, coords.x_axis.y, coords.x_axis.z],
            coords_y_axis: [coords.y_axis.x, coords.y_axis.y, coords.y_axis.z],
            coords_z_axis: [coords.z_axis.x, coords.z_axis.y, coords.z_axis.z],
            uncoords_origin: [uncoords.origin.x, uncoords.origin.y, uncoords.origin.z],
            uncoords_x_axis: [uncoords.x_axis.x, uncoords.x_axis.y, uncoords.x_axis.z],
            uncoords_y_axis: [uncoords.y_axis.x, uncoords.y_axis.y, uncoords.y_axis.z],
            uncoords_z_axis: [uncoords.z_axis.x, uncoords.z_axis.y, uncoords.z_axis.z],
            fx,
            fy,
            effective_fov_angle: effective,
            viewport_fov_angle: unsafe { (*actor).base.fov_angle },
            is_ortho: matches!(rend_map, 13..=15),
            is_wireframe_zfar: self.access.process_mode().is_editor && rend_map == 1,
            far_plane_scale: [1.0, 2.0, 4.0]
                [DRAW_DISTANCE.load(std::sync::atomic::Ordering::Relaxed).min(2) as usize],
            gamma: self.read_f32(unsafe { ptr::addr_of!((*self.device).gamma) }),
            light_color_intensity: 0.0,
            light_map_intensity: 0.0,
        };
        self.call.borrow_mut().scene = Some(scene);
        Ok(())
    }
    pub(super) fn wire(&self) -> RuntimeResult<bool> {
        let frame = self.call.borrow().frame;
        if frame.is_null() {
            return Ok(false);
        }
        let vp = unsafe { (*frame).viewport.cast::<UViewport>() };
        if vp.is_null() {
            return Ok(false);
        }
        let actor = unsafe { (*vp).actor.cast::<hp2_abi::engine::generated::APlayerPawn>() };
        Ok(!actor.is_null() && unsafe { (*actor).rend_map == 1 })
    }
    pub(super) fn scene_update(&self, update: impl FnOnce(&mut hp2_wgpu::SceneFrame)) -> RuntimeResult<()> {
        let mut c = self.call.borrow_mut();
        update(
            c.scene
                .as_mut()
                .ok_or_else(|| RuntimeError::new("Canonical scene update preceded SceneFields"))?,
        );
        Ok(())
    }
    pub(super) fn scene_read(&self, read: impl FnOnce(&hp2_wgpu::SceneFrame) -> i64) -> RuntimeResult<i64> {
        let c = self.call.borrow();
        Ok(read(
            c.scene.as_ref().ok_or_else(|| RuntimeError::new("Canonical scene read preceded SceneFields"))?,
        ))
    }
    pub(super) fn draw_count(&self) -> RuntimeResult<i32> {
        let d = self.device;
        Ok(unsafe {
            match self.action {
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::SetSceneNode => (*d).set_scene_node_call_count,
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTriangles
                | hp2_wgpu::driver_policy::Hp2WgpuDriverAction::TrianglesBody => {
                    (*d).draw_triangles_call_count
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTile => (*d).draw_tile_call_count,
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Draw2DLine => (*d).draw2_d_line_call_count,
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Draw2DPoint => (*d).draw2_d_point_call_count,
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawComplexSurface
                | hp2_wgpu::driver_policy::Hp2WgpuDriverAction::ComplexBody => {
                    (*d).draw_complex_surface_call_count
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::EndFlash => (*d).end_flash_draw_count,
                _ => 0,
            }
        })
    }
    pub(super) fn set_draw_count(&self, count: i32) -> RuntimeResult<()> {
        let d = self.device;
        unsafe {
            match self.action {
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::SetSceneNode => {
                    ptr::addr_of_mut!((*d).set_scene_node_call_count).write_unaligned(count)
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTriangles
                | hp2_wgpu::driver_policy::Hp2WgpuDriverAction::TrianglesBody => {
                    ptr::addr_of_mut!((*d).draw_triangles_call_count).write_unaligned(count)
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTile => {
                    ptr::addr_of_mut!((*d).draw_tile_call_count).write_unaligned(count)
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Draw2DLine => {
                    ptr::addr_of_mut!((*d).draw2_d_line_call_count).write_unaligned(count)
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Draw2DPoint => {
                    ptr::addr_of_mut!((*d).draw2_d_point_call_count).write_unaligned(count)
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawComplexSurface
                | hp2_wgpu::driver_policy::Hp2WgpuDriverAction::ComplexBody => {
                    ptr::addr_of_mut!((*d).draw_complex_surface_call_count).write_unaligned(count)
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::EndFlash => {
                    ptr::addr_of_mut!((*d).end_flash_draw_count).write_unaligned(count)
                }
                _ => {}
            }
        }
        Ok(())
    }
    pub(super) fn log_draw_counts(&self) -> RuntimeResult<()> {
        let d = self.device;
        let c = unsafe {
            (
                (*d).set_scene_node_call_count,
                (*d).draw2_d_line_call_count,
                (*d).draw_tile_call_count,
                (*d).draw2_d_point_call_count,
                (*d).draw_triangles_call_count,
                (*d).draw_complex_surface_call_count,
            )
        };
        self.log("Init",&format!("WgpuDrv: SetSceneNode calls={} Draw2DLine calls={} DrawTile calls={} Draw2DPoint calls={} DrawTriangles calls={} DrawComplexSurface calls={}",c.0,c.1,c.2,c.3,c.4,c.5))
    }
    pub(super) fn log_first_draw(&self) -> RuntimeResult<()> {
        match self.action {
            hp2_wgpu::driver_policy::Hp2WgpuDriverAction::SetSceneNode => {
                let s = self.call.borrow().scene.ok_or_else(|| RuntimeError::new("Missing scene state"))?;
                self.log(
                    "Init",
                    &format!(
                        "WgpuDrv: SetSceneNode first call: is_ortho={} fx={} fy={} effective_fov={}",
                        s.is_ortho, s.fx, s.fy, s.effective_fov_angle
                    ),
                )
            }
            hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTriangles
            | hp2_wgpu::driver_policy::Hp2WgpuDriverAction::TrianglesBody => {
                let c = self.call.borrow();
                let f = if c.info.is_null() { -1 } else { unsafe { (*c.info).format } };
                self.log(
                    "Init",
                    &format!(
                        "WgpuDrv: DrawTriangles first call: OutVertexCount={} CacheID={} Format={}",
                        c.output_count, c.cache_id, f
                    ),
                )
            }
            hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTile => {
                let c = self.call.borrow();
                self.log(
                    "Init",
                    &format!(
                        "WgpuDrv: DrawTile first call: X={} Y={} XL={} YL={} CacheID={}",
                        c.tile[0], c.tile[1], c.tile[2], c.tile[3], c.cache_id
                    ),
                )
            }
            _ => self.log("Init", "WgpuDrv: first draw call"),
        }
    }
    pub(super) fn read_index(&self, index: usize) -> RuntimeResult<u16> {
        let c = self.call.borrow();
        if c.indices.is_null() || index >= usize::try_from(c.num_indices.max(0)).unwrap_or(0) {
            return Err(RuntimeError::new("Canonical triangle index span is invalid"));
        }
        Ok(unsafe { c.indices.add(index).read_unaligned() })
    }
    pub(super) fn point_exists(&self, index: usize) -> RuntimeResult<bool> {
        let c = self.call.borrow();
        if c.points.is_null() || index >= usize::try_from(c.num_points.max(0)).unwrap_or(0) {
            return Ok(false);
        }
        Ok(!unsafe { c.points.add(index).read_unaligned() }.is_null())
    }
    pub(super) fn allocate_vertices(&self, count: usize, indexed: bool) -> RuntimeResult<()> {
        let action = self.action;
        {
            let mut c = self.call.borrow_mut();
            c.output_count = count;
            c.indexed = indexed;
            match action {
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTriangles => {
                    c.vertices.resize_with(count, || unsafe { std::mem::zeroed() })
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawComplexSurface => {
                    c.complex_vertices.resize_with(count, || unsafe { std::mem::zeroed() })
                }
                _ => return Err(RuntimeError::new("Vertex allocation occurred outside a draw policy")),
            }
        }
        let nested = self.clone();
        match action {
            hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTriangles => {
                with_policy(nested, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::TrianglesBody)?;
            }
            hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawComplexSurface => {
                with_policy(nested, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::ComplexBody)?;
            }
            _ => unreachable!(),
        }
        Ok(())
    }
    pub(super) fn fill_vertex(&self, out: usize, index: usize) -> RuntimeResult<()> {
        let mut c = self.call.borrow_mut();
        match self.action {
            hp2_wgpu::driver_policy::Hp2WgpuDriverAction::TrianglesBody => {
                if out >= c.vertices.len() || c.points.is_null() {
                    return Err(RuntimeError::new("Canonical triangle output vertex is out of bounds"));
                }
                let p = unsafe { c.points.add(index).read_unaligned() };
                if p.is_null() {
                    return Err(RuntimeError::new("Canonical triangle input vertex is null"));
                }
                let p = unsafe { p.read_unaligned() };
                c.vertices[out] = hp2_wgpu::draw::GouraudVertexInput {
                    coords: [p.base.base.base.point.x, p.base.base.base.point.y, p.base.base.base.point.z],
                    tex_coords: [p.u, p.v],
                    light_color: [p.base.light.x, p.base.light.y, p.base.light.z, p.base.light.w],
                    fog_color: [p.base.fog.x, p.base.fog.y, p.base.fog.z, p.base.fog.w],
                };
            }
            hp2_wgpu::driver_policy::Hp2WgpuDriverAction::ComplexBody => {
                if out >= c.complex_vertices.len() || c.current_poly.is_null() {
                    return Err(RuntimeError::new("Canonical complex vertex index is invalid"));
                }
                let points = unsafe { ptr::addr_of!((*c.current_poly).pts).cast::<*mut c_void>() };
                let transform = unsafe {
                    points.add(index).read_unaligned().cast::<hp2_abi::engine::generated::FTransform>()
                };
                if transform.is_null() {
                    return Err(RuntimeError::new("Canonical complex transform is null"));
                }
                let point = unsafe { transform.read_unaligned() }.base.point;
                c.complex_vertices[out] =
                    hp2_wgpu::draw::ComplexVertexInput { coords: [point.x, point.y, point.z] };
            }
            _ => return Err(RuntimeError::new("Vertex fill occurred outside a draw body")),
        }
        Ok(())
    }
    fn surface_info_ptr(&self, light: bool, fog: bool) -> RuntimeResult<*mut FTextureInfo> {
        let surface = self.call.borrow().surface;
        if surface.is_null() {
            return Err(RuntimeError::new("Canonical complex surface is null"));
        }
        let info = unsafe {
            if light {
                (*surface).light_map
            } else if fog {
                (*surface).fog_map
            } else {
                (*surface).texture
            }
        }
        .cast::<FTextureInfo>();
        if info.is_null() {
            return Err(RuntimeError::new("Canonical complex surface texture is null"));
        }
        Ok(info)
    }
    pub(super) fn surface_field_ptr(
        &self,
        f: impl FnOnce(&FSurfaceInfo) -> *mut c_void,
    ) -> RuntimeResult<*mut c_void> {
        let surface = self.call.borrow().surface;
        if surface.is_null() {
            return Err(RuntimeError::new("Canonical complex surface is null"));
        }
        Ok(unsafe { f(&*surface) })
    }
    pub(super) fn upload_surface_texture(&self, diffuse: bool, fog: bool) -> RuntimeResult<u64> {
        let info = self.surface_info_ptr(!diffuse && !fog, fog)?;
        {
            let mut c = self.call.borrow_mut();
            c.info = info;
            c.upload_poly_flags = if diffuse { c.poly_flags } else { 0 };
        }
        let id = self.upload_for_draw()?;
        let mut c = self.call.borrow_mut();
        if diffuse {
            c.diffuse_cache_id = id;
        } else if fog {
            c.fog_cache_id = id;
        } else {
            c.light_cache_id = id;
        }
        Ok(id)
    }
    pub(super) fn fog_mip(&self) -> RuntimeResult<bool> {
        let info = self.surface_info_ptr(false, true)?;
        let mip = unsafe { (*info).mips[0].cast::<FMipmapBase>() };
        self.call.borrow_mut().current_mip = mip;
        Ok(!mip.is_null())
    }
    pub(super) fn surface_axes(&self) -> RuntimeResult<()> {
        let facet = self.call.borrow().facet;
        if facet.is_null() {
            return Err(RuntimeError::new("Canonical surface facet is null"));
        }
        let coords = unsafe { (*facet).map_coords };
        let dot = hp2_core::math::vector_dot;
        let mut c = self.call.borrow_mut();
        c.x_axis = [coords.x_axis.x, coords.x_axis.y, coords.x_axis.z, dot(coords.x_axis, coords.origin)];
        c.y_axis = [coords.y_axis.x, coords.y_axis.y, coords.y_axis.z, dot(coords.y_axis, coords.origin)];
        Ok(())
    }
    pub(super) fn first_poly(&self) -> RuntimeResult<bool> {
        let facet = self.call.borrow().facet;
        if facet.is_null() {
            return Err(RuntimeError::new("Canonical surface facet is null"));
        }
        let poly = unsafe { (*facet).polys.cast::<FSavedPoly>() };
        self.call.borrow_mut().current_poly = poly;
        Ok(!poly.is_null())
    }
    pub(super) fn next_poly(&self) -> RuntimeResult<bool> {
        let poly = self.call.borrow().current_poly;
        if poly.is_null() {
            return Ok(false);
        }
        let next = unsafe { (*poly).next.cast::<FSavedPoly>() };
        self.call.borrow_mut().current_poly = next;
        Ok(!next.is_null())
    }
    pub(super) fn light_material(&self) -> RuntimeResult<()> {
        let info = self.surface_info_ptr(true, false)?;
        let i = unsafe { &*info };
        let layer = hp2_wgpu::ComplexTextureLayer {
            cache_id: self.call.borrow().light_cache_id,
            u_scale: i.u_scale,
            v_scale: i.v_scale,
            pan_x: i.pan.x,
            pan_y: i.pan.y,
        };
        self.call.borrow_mut().light_material = layer;
        Ok(())
    }
    pub(super) fn fog_material(&self) -> RuntimeResult<()> {
        let info = self.surface_info_ptr(false, true)?;
        let i = unsafe { &*info };
        let layer = hp2_wgpu::ComplexTextureLayer {
            cache_id: self.call.borrow().fog_cache_id,
            u_scale: i.u_scale,
            v_scale: i.v_scale,
            pan_x: i.pan.x,
            pan_y: i.pan.y,
        };
        self.call.borrow_mut().fog_material = layer;
        Ok(())
    }
    pub(super) fn read_texture_alpha(&self) -> RuntimeResult<()> {
        let info = self.texture_info()?;
        let texture = unsafe { (*info).texture.cast::<UTexture>() };
        if texture.is_null() {
            return Err(RuntimeError::new("Canonical texture alpha requested without UTexture"));
        }
        self.call.borrow_mut().texture_alpha = unsafe { (*texture).alpha };
        Ok(())
    }
    pub(super) fn read_texture_material(&self) -> RuntimeResult<()> {
        let info = if self.call.borrow().surface.is_null() {
            self.texture_info()?
        } else {
            self.surface_info_ptr(false, false)?
        };
        let texture = unsafe { (*info).texture.cast::<UTexture>() };
        if texture.is_null() {
            return Err(RuntimeError::new("Canonical texture material requested without UTexture"));
        }
        let t = unsafe { &*texture };
        let mut c = self.call.borrow_mut();
        c.diffuse = t.diffuse;
        c.specular = t.specular;
        c.texture_alpha = t.alpha;
        Ok(())
    }
    pub(super) fn submit(&self) -> RuntimeResult<bool> {
        let action = self.action;
        let d = self.device;
        let c = self.call.borrow();
        self.with_resources(|resources| {
            let Some(created) = resources.created.as_ref() else {
                return Err(RuntimeError::new("Canonical WGPU device is unavailable"));
            };
            match action {
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::SetSceneNode => {
                    let scene =
                        c.scene.ok_or_else(|| RuntimeError::new("SetSceneNode has no scene state"))?;
                    resources.loop_state.set_scene_node(&created.device, &created.queue, &scene);
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::TrianglesBody => {
                    let info = c.info;
                    let (u_scale, v_scale, texture) =
                        unsafe { ((*info).u_scale, (*info).v_scale, (*info).texture.cast::<UTexture>()) };
                    let (alpha, diffuse) = if texture.is_null() {
                        (None, None)
                    } else {
                        (Some(c.texture_alpha), Some(c.diffuse))
                    };
                    resources.loop_state.queue_triangles(
                        hp2_wgpu::TrianglesDrawRequest {
                            cache_id: c.cache_id,
                            poly_flags: c.poly_flags,
                            u_scale,
                            v_scale,
                            texture_alpha: alpha,
                            diffuse,
                        },
                        &c.vertices,
                    );
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTile => {
                    let info = c.info;
                    let (u_scale, v_scale, texture) =
                        unsafe { ((*info).u_scale, (*info).v_scale, (*info).texture.cast::<UTexture>()) };
                    let f = c.frame;
                    if f.is_null() {
                        return Err(RuntimeError::new("DrawTile has no FSceneNode"));
                    }
                    resources.loop_state.queue_tile(hp2_wgpu::TileDrawRequest {
                        cache_id: c.cache_id,
                        x: c.tile[0],
                        y: c.tile[1],
                        xl: c.tile[2],
                        yl: c.tile[3],
                        u: c.tile[4],
                        v: c.tile[5],
                        ul: c.tile[6],
                        vl: c.tile[7],
                        z: c.tile[8],
                        color: c.color,
                        poly_flags: c.poly_flags,
                        u_scale,
                        v_scale,
                        texture_alpha: (!texture.is_null()).then_some(c.texture_alpha),
                        fx2: unsafe { (*f).fx2 },
                        fy2: unsafe { (*f).fy2 },
                    });
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Draw2DLine => {
                    let f = c.frame;
                    if f.is_null() {
                        return Err(RuntimeError::new("Draw2DLine has no FSceneNode"));
                    }
                    resources.loop_state.queue_line(
                        c.p1,
                        c.p2,
                        unsafe { (*f).fx2 },
                        unsafe { (*f).fy2 },
                        [c.color[0], c.color[1], c.color[2], 1.0],
                        c.line_flags,
                    );
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Draw2DPoint => {
                    let f = c.frame;
                    if f.is_null() {
                        return Err(RuntimeError::new("Draw2DPoint has no FSceneNode"));
                    }
                    resources.loop_state.queue_point(
                        c.tile[0],
                        c.tile[1],
                        c.tile[2],
                        c.tile[3],
                        c.tile[4],
                        unsafe { (*f).fx2 },
                        unsafe { (*f).fy2 },
                        [c.color[0], c.color[1], c.color[2]],
                        c.line_flags,
                    );
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::EndFlash => {
                    let fog = unsafe { ptr::addr_of!((*d).current_flash_fog).read_unaligned() };
                    return Ok(resources.loop_state.queue_end_flash([fog.x, fog.y, fog.z, c.texture_alpha]));
                }
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::ClearZ => resources.loop_state.clear_z(created),
                hp2_wgpu::driver_policy::Hp2WgpuDriverAction::ComplexBody => {
                    let info = self.surface_info_ptr(false, false)?;
                    let (diffuse_scale, diffuse_pan) = unsafe { ((*info).u_scale, (*info).v_scale) };
                    let pan = unsafe { (*info).pan };
                    let req = hp2_wgpu::ComplexSurfaceDrawRequest {
                        diffuse: hp2_wgpu::ComplexTextureLayer {
                            cache_id: c.diffuse_cache_id,
                            u_scale: diffuse_scale,
                            v_scale: diffuse_pan,
                            pan_x: pan.x,
                            pan_y: pan.y,
                        },
                        light_map: c.has_light.then_some(c.light_material),
                        fog_map: c.has_fog.then_some(c.fog_material),
                        poly_flags: c.poly_flags,
                        texture_fields: c.has_texture.then_some((c.diffuse, c.specular, c.texture_alpha)),
                        c_alpha: c.c_alpha,
                        x_axis: c.x_axis,
                        y_axis: c.y_axis,
                    };
                    resources.loop_state.queue_complex_surface(req, &c.complex_vertices);
                }
                _ => {
                    return Err(RuntimeError::new(
                        "Canonical render Submit called outside an implemented draw action",
                    ));
                }
            }
            Ok(false)
        })
    }
}
