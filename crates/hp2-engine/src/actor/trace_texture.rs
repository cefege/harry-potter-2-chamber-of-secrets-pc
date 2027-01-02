//! `AActor::TraceTexture` policy over `TraceTextureOps`.

use super::*;

/// Typed source operations for `AActor::TraceTexture`. Calls remain explicit
/// so adapter callbacks and reentrant reads retain their native order.
pub trait TraceTextureOps {
    type Error;
    /// Traces from `start` to `end` and returns the hit BSP surface (or null) and hit location.
    ///
    /// # Safety
    /// `actor` must be a live actor whose `XLevel` is a live level.
    unsafe fn trace_texture_hit(
        &mut self,
        actor: *mut AActor,
        end: FVector,
        start: FVector,
    ) -> Result<(*mut FBspSurf, FVector), Self::Error>;
    /// Returns the BSP model of the actor's level.
    ///
    /// # Safety
    /// `actor` must be a live actor whose `XLevel` is a live level.
    unsafe fn actor_level_model(&mut self, actor: *mut AActor) -> Result<*mut UModel, Self::Error>;
    /// Returns the surface's texture (possibly null).
    ///
    /// # Safety
    /// `surf` must be a non-null surface returned by [`Self::trace_texture_hit`] whose model is still live.
    unsafe fn surface_texture(&mut self, surf: *mut FBspSurf) -> Result<*mut c_void, Self::Error>;
    /// Returns the surface's `PolyFlags`.
    ///
    /// # Safety
    /// `surf` must be a non-null surface of a live model.
    unsafe fn surface_flags(&mut self, surf: *mut FBspSurf) -> Result<u32, Self::Error>;
    /// Returns the texture's `PolyFlags`.
    ///
    /// # Safety
    /// `texture` must be a non-null live `UTexture`.
    unsafe fn texture_flags(&mut self, texture: *mut c_void) -> Result<u32, Self::Error>;
    /// Returns the number of decals on the surface.
    ///
    /// # Safety
    /// `surf` must be a non-null surface of a live model.
    unsafe fn decal_count(&mut self, surf: *mut FBspSurf) -> Result<i32, Self::Error>;
    /// Returns the surface's `vNormal` index into the model's vectors.
    ///
    /// # Safety
    /// `surf` must be a non-null surface of a live model.
    unsafe fn surface_normal_index(&mut self, surf: *mut FBspSurf) -> Result<i32, Self::Error>;
    /// Returns the surface's `pBase` index into the model's points.
    ///
    /// # Safety
    /// `surf` must be a non-null surface of a live model.
    unsafe fn surface_base_index(&mut self, surf: *mut FBspSurf) -> Result<i32, Self::Error>;
    /// Returns a pointer to `model.Vectors[index]`.
    ///
    /// # Safety
    /// `model` must be a live `UModel` and `index` a valid vector index; the result
    /// is valid until the model's vector array changes.
    unsafe fn model_vector(&mut self, model: *mut UModel, index: i32) -> Result<*const c_void, Self::Error>;
    /// Returns a pointer to `model.Points[index]`.
    ///
    /// # Safety
    /// `model` must be a live `UModel` and `index` a valid point index; the result
    /// is valid until the model's point array changes.
    unsafe fn model_point(&mut self, model: *mut UModel, index: i32) -> Result<*const c_void, Self::Error>;
    /// Returns a pointer to the surface's `index`th decal.
    ///
    /// # Safety
    /// `surf` must be a non-null surface of a live model and `index` must be below
    /// [`Self::decal_count`]; the result is valid until the decal list changes.
    unsafe fn decal_at(&mut self, surf: *mut FBspSurf, index: i32) -> Result<*mut FDecal, Self::Error>;
    /// Returns the decal's four vertices.
    ///
    /// # Safety
    /// `decal` must be a live decal obtained from [`Self::decal_at`].
    unsafe fn decal_vertices(&mut self, decal: *mut FDecal) -> Result<*const [FVector; 4], Self::Error>;
    /// Returns the texture of the decal's actor (possibly null).
    ///
    /// # Safety
    /// `decal` must be a live decal obtained from [`Self::decal_at`] whose actor is null or live.
    unsafe fn decal_texture(&mut self, decal: *mut FDecal) -> Result<*mut c_void, Self::Error>;
}

/// `AActor::TraceTexture` over `ops`: returns the hit surface or decal texture.
///
/// # Safety
/// `actor` must be a live actor whose level model outlives the call, and `flags`
/// must be a writable `i32`. Every pointer `ops` returns (surfaces, model
/// vectors/points, decals and their vertex arrays) must be valid to read for the call.
pub unsafe fn trace_texture_with_ops<O: TraceTextureOps>(
    ops: &mut O,
    actor: *mut AActor,
    flags: *mut i32,
    end: FVector,
    start: FVector,
    trace_decals: bool,
) -> Result<*mut c_void, O::Error> {
    unsafe {
        let (surf, hit_location) = ops.trace_texture_hit(actor, end, start)?;
        let model = ops.actor_level_model(actor)?;
        *flags = 0;
        if surf.is_null() {
            return Ok(ptr::null_mut());
        }
        let mut texture = ops.surface_texture(surf)?;
        let texture_flags = if texture.is_null() { 0 } else { ops.texture_flags(texture)? };
        *flags = (ops.surface_flags(surf)? | texture_flags) as i32;
        if trace_decals && ops.decal_count(surf)? != 0 {
            let normal_index = ops.surface_normal_index(surf)?;
            let normal = ops.model_vector(model, normal_index)?;
            let base_index = ops.surface_base_index(surf)?;
            let base = ops.model_point(model, base_index)?;
            let mut index = 0;
            while index < ops.decal_count(surf)? {
                let decal = ops.decal_at(surf, index)?;
                let vertices = ops.decal_vertices(decal)?;
                if point_inside_quad(
                    sub_vec(hit_location, *base.cast::<FVector>()),
                    &*vertices,
                    *normal.cast::<FVector>(),
                ) && !ops.decal_texture(decal)?.is_null()
                {
                    texture = ops.decal_texture(decal)?;
                }
                index += 1;
            }
        }
        Ok(texture)
    }
}

/// Retained public service-table wrapper for existing callers.
///
/// # Safety
/// `actor` must be a live actor in a level with a BSP model, `trace_end` and
/// `trace_start` must be readable `FVector`s, and `flags` must be a writable `i32`.
/// `svc` must hold the engine's valid native thunks.
pub unsafe fn trace_texture(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    trace_end: *const FVector,
    trace_start: *const FVector,
    flags: *mut i32,
    trace_decals: bool,
) -> Result<*mut c_void, i32> {
    struct Ops<'a>(&'a Hp2ActorServices);
    impl TraceTextureOps for Ops<'_> {
        type Error = i32;
        unsafe fn trace_texture_hit(
            &mut self,
            actor: *mut AActor,
            end: FVector,
            start: FVector,
        ) -> Result<(*mut FBspSurf, FVector), i32> {
            let mut location = FVector { x: 0.0, y: 0.0, z: 0.0 };
            let surf = unsafe {
                self.0.trace_line_texture_hit(
                    actor.cast(),
                    (&end as *const FVector).cast(),
                    (&start as *const FVector).cast(),
                    (&mut location as *mut FVector).cast(),
                )?
            };
            Ok((surf.cast(), location))
        }
        unsafe fn actor_level_model(&mut self, actor: *mut AActor) -> Result<*mut UModel, i32> {
            unsafe { self.0.actor_x_level_model(actor.cast()).map(|p| p.cast()) }
        }
        unsafe fn surface_texture(&mut self, surf: *mut FBspSurf) -> Result<*mut c_void, i32> {
            unsafe { self.0.bsp_surf_texture(surf.cast()) }
        }
        unsafe fn surface_flags(&mut self, surf: *mut FBspSurf) -> Result<u32, i32> {
            unsafe { self.0.bsp_surf_poly_flags(surf.cast()) }
        }
        unsafe fn texture_flags(&mut self, texture: *mut c_void) -> Result<u32, i32> {
            unsafe { self.0.texture_poly_flags(texture) }
        }
        unsafe fn decal_count(&mut self, surf: *mut FBspSurf) -> Result<i32, i32> {
            unsafe { self.0.bsp_surf_decal_count(surf.cast()) }
        }
        unsafe fn surface_normal_index(&mut self, surf: *mut FBspSurf) -> Result<i32, i32> {
            unsafe { self.0.bsp_surf_v_normal(surf.cast()) }
        }
        unsafe fn surface_base_index(&mut self, surf: *mut FBspSurf) -> Result<i32, i32> {
            unsafe { self.0.bsp_surf_p_base(surf.cast()) }
        }
        unsafe fn model_vector(&mut self, model: *mut UModel, index: i32) -> Result<*const c_void, i32> {
            unsafe { self.0.model_vector(model.cast(), index) }
        }
        unsafe fn model_point(&mut self, model: *mut UModel, index: i32) -> Result<*const c_void, i32> {
            unsafe { self.0.model_point(model.cast(), index) }
        }
        unsafe fn decal_at(&mut self, surf: *mut FBspSurf, index: i32) -> Result<*mut FDecal, i32> {
            unsafe { self.0.bsp_surf_decal(surf.cast(), index).map(|p| p.cast()) }
        }
        unsafe fn decal_vertices(&mut self, decal: *mut FDecal) -> Result<*const [FVector; 4], i32> {
            unsafe { self.0.decal_vertices(decal.cast()).map(|p| p.cast()) }
        }
        unsafe fn decal_texture(&mut self, decal: *mut FDecal) -> Result<*mut c_void, i32> {
            unsafe { self.0.decal_actor_texture(decal.cast()) }
        }
    }
    unsafe { trace_texture_with_ops(&mut Ops(svc), actor, flags, *trace_end, *trace_start, trace_decals) }
}
