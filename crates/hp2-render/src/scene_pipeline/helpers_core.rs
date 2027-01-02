//! Scene helper core: dynamic-item stacks, sprite and particle setup helpers.

use super::{Hp2SceneStackServices, allocate_stack};
use crate::RenderError;
use crate::particle::{
    FVF_OUT_XMAX, FVF_OUT_XMIN, FVF_OUT_YMAX, FVF_OUT_YMIN, ParticleFrame, compute_outcode, lerp_vector, madd,
};
use hp2_abi::render_particle::{FTransTexture, FTransform};
use hp2_abi::render_scene::{FDynamicsCache, FSceneNode, FStampedPoint, FVert, FVolActorLink, TArrayRaw};
use hp2_abi::render_span::{FRasterSpan, FSpanBuffer};
use hp2_abi::{FCoords, FVector};
use hp2_core::math::vector_dot as dot;
use std::{ffi::c_void, mem::size_of, ptr};

#[repr(C)]
pub struct Hp2ScenePipelineHelperServices {
    pub context: *mut c_void,
    pub memory: Hp2SceneStackServices,
    pub stacks: [*mut c_void; 2],
    /// Begins the native VectorMem transform lifetime; never allocates.
    pub construct: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
}
unsafe fn allocate_transform(
    s: &Hp2ScenePipelineHelperServices,
    pool: usize,
    texture: i32,
) -> Result<*mut FTransform, i32> {
    let bytes = if texture == 0 { size_of::<FTransform>() } else { size_of::<FTransTexture>() };
    unsafe {
        let p = allocate_stack(
            &s.memory,
            s.context,
            s.stacks[pool],
            bytes,
            crate::span::DEFAULT_ALIGNMENT as i32,
            if pool == 0 { 1 } else { 2 },
        )?;
        if pool == 1 && (s.construct)(s.context, p.cast()) == 0 {
            return Err(1);
        }
        Ok(p.cast())
    }
}
#[repr(C)]
pub struct Hp2ScenePipelineHelperClipBsp {
    pub frame: *const FSceneNode,
    pub vertices: *const FVert,
    pub count: i32,
    pub points: *const FVector,
    pub cache: *mut FStampedPoint,
    pub stamp: u32,
    pub scratch: *mut *mut FTransform,
    pub capacity: i32,
    pub num_transform: *mut i32,
    pub num_points: *mut i32,
    pub num_clip: *mut i32,
}
#[inline]
unsafe fn increment(p: *mut i32) {
    if !p.is_null() {
        unsafe {
            *p = (*p).wrapping_add(1);
        }
    }
}
#[inline]
pub fn particle_frame(f: &FSceneNode) -> ParticleFrame {
    ParticleFrame {
        proj_z: f.proj.z,
        rproj_z: f.r_proj.z,
        fx15: f.fx15,
        fy15: f.fy15,
        prjxm: f.prj_xm,
        prjxp: f.prj_xp,
        prjym: f.prj_ym,
        prjyp: f.prj_yp,
    }
}
#[inline]
pub fn transform(p: FVector, c: &FCoords) -> FVector {
    hp2_core::math::vector_transform_point(p, *c)
}
pub fn pipe(result: &mut FTransform, frame: &FSceneNode, input: FVector) {
    result.point = transform(input, &frame.coords);
    let f = particle_frame(frame);
    result.flags = compute_outcode(&f, &result.point);
    if result.flags == 0 {
        crate::particle_shard::project(result, &f);
    }
}

/// Pointer graphs are accessed only for individual loads/stores. No reference into
/// engine-owned storage survives an allocation callback.
///
/// # Safety
/// `src` and `dots` must each hold `count` readable entries, every `src` entry pointing
/// to a valid `FTransform`; `dest` must have room for `2 * count` pointers, `frame` must
/// point to a live `FSceneNode`, `result` must be writable, and `s.stacks[0]` plus
/// `s.memory` must be the live stack and services new clip vertices are pushed onto.
pub unsafe fn clip(
    s: &Hp2ScenePipelineHelperServices,
    frame: *const FSceneNode,
    dest: *mut *mut FTransform,
    src: *const *mut FTransform,
    count: i32,
    dots: *const f32,
    texture: i32,
    result: *mut i32,
) -> i32 {
    unsafe {
        let mut n = 0usize;
        for i in 0..count as usize {
            let j = if i == 0 { count as usize - 1 } else { i - 1 };
            let a = *dots.add(j);
            let b = *dots.add(i);
            if a >= 0.0 {
                *dest.add(n) = *src.add(j);
                n += 1;
            }
            if (a >= 0.0) != (b >= 0.0) {
                let t = match allocate_transform(s, 0, texture) {
                    Ok(p) => p,
                    Err(_) => return 0,
                };
                *dest.add(n) = t;
                n += 1;
                let p = (*(*src.add(j))).point;
                let q = (*(*src.add(i))).point;
                ptr::addr_of_mut!((*t).point).write(lerp_vector(a / (a - b), &p, &q));
                crate::particle_shard::project_raw(t, (*t).point, &particle_frame(&*frame));
            }
        }
        *result = n as i32;
        1
    }
}

/// Transforms, caches and clips one BSP node polygon against the frame's view planes.
///
/// # Safety
/// `a.frame` must be a live frame; `a.vertices` must hold `a.count` (at most 24) entries
/// whose `p_vertex` indexes `a.points` and `a.cache`; `a.scratch` must hold six rows of
/// `a.capacity` pointers; the `num_*` counters may be null. `result` and `count` must be
/// writable and `s` must satisfy the requirements of `clip`.
pub unsafe fn clip_bsp(
    s: &Hp2ScenePipelineHelperServices,
    a: &Hp2ScenePipelineHelperClipBsp,
    result: *mut *mut *mut FTransform,
    count: *mut i32,
) -> i32 {
    unsafe {
        increment(a.num_transform);
        let mut all = 0u8;
        let mut reject = FVF_OUT_XMIN | FVF_OUT_XMAX | FVF_OUT_YMIN | FVF_OUT_YMAX;
        let mut n = a.count;
        for i in 0..n as usize {
            let index = (*a.vertices.add(i)).p_vertex as usize;
            if (*a.cache.add(index)).stamp != a.stamp {
                (*a.cache.add(index)).stamp = a.stamp;
                let p = match allocate_transform(s, 1, 0) {
                    Ok(p) => p,
                    Err(_) => return 0,
                };
                (*a.cache.add(index)).point = p;
                crate::particle_shard::pipe_raw(p, &*a.frame, *a.points.add(index));
                increment(a.num_points);
            }
            let p = (*a.cache.add(index)).point;
            *a.scratch.add(i) = p;
            reject &= (*p).flags;
            all |= (*p).flags;
        }
        if reject != 0 {
            *count = 0;
            return 1;
        }
        increment(a.num_clip);
        let mut src = a.scratch;
        // The native scratch has six capacity-sized rows, matching the original
        // distinct static arrays and preserving result lifetime through rasterization.
        let mut dots = [0.0f32; 24];
        for plane in 0..5usize {
            let bit = match plane {
                0 => FVF_OUT_XMIN,
                1 => FVF_OUT_XMAX,
                2 => FVF_OUT_YMIN,
                3 => FVF_OUT_YMAX,
                _ => 0,
            };
            if plane < 4 && all & bit == 0 {
                continue;
            }
            if plane == 4 && (*a.frame).near_clip.w == 0.0 {
                continue;
            }
            let mut negative = false;
            for (i, d) in dots.iter_mut().enumerate().take(n as usize) {
                let p = (*(*src.add(i))).point;
                let f = &*a.frame;
                *d = match plane {
                    0 => madd(f.prj_xm, p.z, p.x),
                    1 => madd(f.prj_xp, p.z, -p.x),
                    2 => madd(f.prj_ym, p.z, p.y),
                    3 => madd(f.prj_yp, p.z, -p.y),
                    _ => {
                        dot(p, FVector { x: f.near_clip.x, y: f.near_clip.y, z: f.near_clip.z })
                            - f.near_clip.w
                    }
                };
                negative |= *d < 0.0;
            }
            if plane == 4 && !negative {
                continue;
            }
            let dest = a.scratch.add((plane + 1) * a.capacity as usize);
            if clip(s, a.frame, dest, src, n, dots.as_ptr(), 0, &mut n) == 0 {
                return 0;
            }
            if n == 0 {
                *count = 0;
                return 1;
            }
            src = dest;
        }
        *result = src;
        *count = n;
        1
    }
}

#[repr(C)]
pub struct Hp2ScenePipelineHelperRaster {
    pub start_y: i32,
    pub end_y: i32,
    pub start_x: i32,
    pub end_x: i32,
}
/// Computes a clipped polygon's screen bounds and fills its raster edge table.
///
/// # Safety
/// `pts` must hold `n` (at least 1) pointers to writable `FTransform`s, whose Y values may
/// be clamped in place; `raster` must be writable for rows `0..end_y`; `span` may be null
/// or point to a live `FSpanBuffer`; `rejects` and `polys` may be null or writable.
pub unsafe fn setup_raster(
    pts: *const *mut FTransform,
    n: i32,
    span: *const FSpanBuffer,
    end_y: i32,
    raster: *mut FRasterSpan,
    bounds: &mut Hp2ScenePipelineHelperRaster,
    rejects: *mut i32,
    polys: *mut i32,
) -> i32 {
    unsafe {
        let first = *pts;
        bounds.start_y = (*first).int_y;
        bounds.end_y = bounds.start_y;
        bounds.start_x = (*first).screen_x as i32;
        bounds.end_x = bounds.start_x;
        for i in 1..n as usize {
            let p = *pts.add(i);
            let y = (*p).int_y;
            let x = (*p).screen_x as i32;
            if y < bounds.start_y {
                bounds.start_y = y;
            } else if y > bounds.end_y {
                bounds.end_y = y;
            }
            if x < bounds.start_x {
                bounds.start_x = x;
            } else if x > bounds.end_x {
                bounds.end_x = x;
            }
        }
        if bounds.start_y < 0 || bounds.end_y > end_y {
            bounds.start_y = bounds.start_y.clamp(0, end_y);
            bounds.end_y = bounds.end_y.clamp(0, end_y);
            for i in 0..n as usize {
                let p = *pts.add(i);
                (*p).int_y = (*p).int_y.clamp(0, end_y);
                (*p).screen_y = (*p).int_y as f32;
            }
        }
        if !span.is_null()
            && crate::span::box_is_visible(&*span, bounds.start_x, bounds.start_y, bounds.end_x, bounds.end_y)
                == 0
        {
            increment(rejects);
            return 0;
        }
        increment(polys);
        for i in 0..n as usize {
            let p0 = *pts.add(if i == 0 { n as usize - 1 } else { i - 1 });
            let p1 = *pts.add(i);
            if (*p0).int_y == (*p1).int_y {
                continue;
            }
            let index = usize::from((*p1).int_y > (*p0).int_y);
            let (top, bot) = if index == 1 { (p0, p1) } else { (p1, p0) };
            let adj = (*top).int_y as f32 - (*top).screen_y;
            let fdx = 65536.0 * ((*bot).screen_x - (*top).screen_x) / ((*bot).screen_y - (*top).screen_y);
            let mut x = madd(65536.0, (*top).screen_x, adj * fdx) as i32 as u32;
            let dx = fdx as i32 as u32;
            for y in (*top).int_y..(*bot).int_y {
                x = x.wrapping_add(dx);
                (*raster.add(y as usize)).x[index] = (x as i32) >> 16;
            }
        }
        1
    }
}

#[repr(C)]
pub struct Hp2ScenePipelineHelperCache {
    pub context: *mut c_void,
    pub point_count: i32,
    pub node_count: i32,
    pub point_capacity: i32,
    pub dynamics_capacity: i32,
    pub stamp: u32,
    pub resize_points: unsafe extern "C" fn(*mut c_void, i32, *mut *mut FStampedPoint) -> i32,
    pub resize_dynamics: unsafe extern "C" fn(*mut c_void, i32, *mut *mut FDynamicsCache) -> i32,
}
/// Grows the stamped-point and dynamics caches to the model's point and node counts.
///
/// # Safety
/// `a.resize_points` and `a.resize_dynamics` must be callable with `a.context`, and on
/// success must return storage for at least `a.point_count` / `a.node_count` elements,
/// which this function initializes.
pub unsafe fn alloc_dynamics(a: &Hp2ScenePipelineHelperCache) -> i32 {
    unsafe {
        if a.point_capacity < a.point_count {
            let mut p = ptr::null_mut();
            if (a.resize_points)(a.context, a.point_count, &mut p) == 0 {
                return 0;
            }
            for i in 0..a.point_count as usize {
                (*p.add(i)).stamp = a.stamp;
            }
        }
        if a.dynamics_capacity < a.node_count {
            let mut p = ptr::null_mut();
            if (a.resize_dynamics)(a.context, a.node_count, &mut p) == 0 {
                return 0;
            }
            ptr::write_bytes(p, 0, a.node_count as usize);
        }
        1
    }
}

#[repr(C)]
pub struct Hp2ScenePipelineHelperLightingActor {
    pub location: FVector,
    pub volume_radius: u8,
    pub tag: *mut i32,
}
#[repr(C)]
pub struct Hp2ScenePipelineHelperLighting {
    pub context: *mut c_void,
    pub memory: Hp2SceneStackServices,
    pub stack: *mut c_void,
    pub frame: *mut FSceneNode,
    /// Model Lights array header; its backing allocation may move during callbacks.
    pub lights: *const c_void,
    pub first_static: i32,
    pub dynamic: *mut FVolActorLink,
    pub first: *mut *mut FVolActorLink,
    pub stamp: u32,
    pub actor:
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut Hp2ScenePipelineHelperLightingActor) -> i32,
    /// Native placement construction only; storage is allocated by the core owner.
    pub construct_static: unsafe extern "C" fn(
        *mut c_void,
        *mut FSceneNode,
        *mut c_void,
        *mut FVolActorLink,
        *mut FVolActorLink,
    ) -> i32,
    pub construct_dynamic:
        unsafe extern "C" fn(*mut c_void, *mut FVolActorLink, *mut FVolActorLink, *mut FVolActorLink) -> i32,
}
pub trait LeafLightingOps {
    type Error;
    /// Reads a light actor's location, volume radius and visibility tag.
    ///
    /// # Safety
    /// `actor` must be a live light actor (a Model Lights entry or a dynamic link's actor);
    /// a non-null `out.tag` must stay writable until the current walk finishes.
    unsafe fn actor(
        &mut self,
        actor: *mut c_void,
        out: &mut Hp2ScenePipelineHelperLightingActor,
    ) -> Result<(), Self::Error>;
    /// Allocates storage for one volumetric link on the active scene stack.
    ///
    /// # Safety
    /// Must be called inside the caller's active scene-stack mark; the returned storage is
    /// uninitialized and valid only until that mark is popped.
    unsafe fn allocate_link(&mut self) -> Result<*mut FVolActorLink, Self::Error>;
    /// Placement-constructs a static volumetric link in `storage`.
    ///
    /// # Safety
    /// `frame` and `actor` must be live, `next` must be null or a live link, and `storage` must
    /// be unconstructed link storage returned by `allocate_link` in the current mark.
    unsafe fn construct_static(
        &mut self,
        frame: *mut FSceneNode,
        actor: *mut c_void,
        next: *mut FVolActorLink,
        storage: *mut FVolActorLink,
    ) -> Result<(), Self::Error>;
    /// Placement-constructs a copy of a dynamic volumetric link in `storage`.
    ///
    /// # Safety
    /// `link` must be a live dynamic link, `next` must be null or a live link, and `storage`
    /// must be unconstructed link storage returned by `allocate_link` in the current mark.
    unsafe fn construct_dynamic(
        &mut self,
        link: *mut FVolActorLink,
        next: *mut FVolActorLink,
        storage: *mut FVolActorLink,
    ) -> Result<(), Self::Error>;
}

/// Shared source walk for static and dynamic leaf volumetrics.
///
/// # Safety
/// All model, frame, link, and stamp pointers must remain live for this walk.
pub unsafe fn leaf_lighting_with_ops<O: LeafLightingOps>(
    ops: &mut O,
    frame: *mut FSceneNode,
    lights: *const c_void,
    first_static: i32,
    mut dynamic: *mut FVolActorLink,
    first: *mut *mut FVolActorLink,
    stamp: u32,
) -> Result<(), O::Error> {
    unsafe {
        if first_static != -1 {
            let mut i = first_static as usize;
            loop {
                let light_array = &*lights.cast::<TArrayRaw>();
                let actor = *light_array.data.cast::<*mut c_void>().add(i);
                if actor.is_null() {
                    break;
                }
                let mut info = Hp2ScenePipelineHelperLightingActor {
                    location: FVector { x: 0.0, y: 0.0, z: 0.0 },
                    volume_radius: 0,
                    tag: ptr::null_mut(),
                };
                ops.actor(actor, &mut info)?;
                if info.tag.is_null() {
                    break;
                }
                if *info.tag != stamp as i32 {
                    *info.tag = stamp as i32;
                    let radius = 25.0 * ((info.volume_radius as i32 + 1) as f32);
                    let mut visible = true;
                    if hp2_core::math::vector_distance_sq((*frame).coords.origin, info.location)
                        > radius * radius
                    {
                        for plane in (*frame).view_planes {
                            if hp2_core::math::plane_dot(plane, info.location) < -radius {
                                visible = false;
                                break;
                            }
                        }
                    }
                    if visible {
                        let storage = ops.allocate_link()?;
                        let next = *first;
                        ops.construct_static(frame, actor, next, storage)?;
                        *first = storage;
                    }
                }
                i += 1;
            }
        }
        while !dynamic.is_null() {
            if (*dynamic).volumetric != 0 {
                let mut info = Hp2ScenePipelineHelperLightingActor {
                    location: FVector { x: 0.0, y: 0.0, z: 0.0 },
                    volume_radius: 0,
                    tag: ptr::null_mut(),
                };
                ops.actor((*dynamic).actor, &mut info)?;
                if info.tag.is_null() {
                    break;
                }
                if *info.tag != stamp as i32 {
                    *info.tag = stamp as i32;
                    let storage = ops.allocate_link()?;
                    let next = *first;
                    ops.construct_dynamic(dynamic, next, storage)?;
                    *first = storage;
                }
            }
            dynamic = (*dynamic).next;
        }
    }
    Ok(())
}

struct NativeLightingOps<'a>(&'a Hp2ScenePipelineHelperLighting);

impl LeafLightingOps for NativeLightingOps<'_> {
    type Error = RenderError;
    unsafe fn actor(
        &mut self,
        actor: *mut c_void,
        out: &mut Hp2ScenePipelineHelperLightingActor,
    ) -> Result<(), Self::Error> {
        if unsafe { (self.0.actor)(self.0.context, actor, out) } != 0 { Ok(()) } else { Err(RenderError) }
    }
    unsafe fn allocate_link(&mut self) -> Result<*mut FVolActorLink, Self::Error> {
        let storage = unsafe {
            allocate_stack(
                &self.0.memory,
                self.0.context,
                self.0.stack,
                size_of::<FVolActorLink>(),
                crate::span::DEFAULT_ALIGNMENT as i32,
                2,
            )
        }
        .map_err(|_| RenderError)?;
        Ok(storage.cast())
    }
    unsafe fn construct_static(
        &mut self,
        frame: *mut FSceneNode,
        actor: *mut c_void,
        next: *mut FVolActorLink,
        storage: *mut FVolActorLink,
    ) -> Result<(), Self::Error> {
        if unsafe { (self.0.construct_static)(self.0.context, frame, actor, next, storage) } != 0 {
            Ok(())
        } else {
            Err(RenderError)
        }
    }
    unsafe fn construct_dynamic(
        &mut self,
        link: *mut FVolActorLink,
        next: *mut FVolActorLink,
        storage: *mut FVolActorLink,
    ) -> Result<(), Self::Error> {
        if unsafe { (self.0.construct_dynamic)(self.0.context, link, next, storage) } != 0 {
            Ok(())
        } else {
            Err(RenderError)
        }
    }
}

/// Collects a leaf's visible static and dynamic volumetric lights through native leaves.
///
/// # Safety
/// `a.frame`, the `a.lights` array header (null-terminated from `a.first_static`), the
/// `a.dynamic` list and `a.first` must stay live for the walk; `a.stack` must be the
/// active scene stack and the callbacks must accept `a.context`.
pub unsafe fn leaf_lighting(a: &Hp2ScenePipelineHelperLighting) -> i32 {
    let mut ops = NativeLightingOps(a);
    match unsafe {
        leaf_lighting_with_ops(&mut ops, a.frame, a.lights, a.first_static, a.dynamic, a.first, a.stamp)
    } {
        Ok(()) => 1,
        Err(RenderError) => 0,
    }
}

/// Core-owned allocation leaf for the renderer's existing BSP clip algorithm.
/// The allocator chooses the active VectorMem stack and preserves engine errors.
pub trait CoreClipBspOps {
    /// Allocates clip scratch memory on the active VectorMem stack.
    ///
    /// # Safety
    /// Must be called while the renderer's active VectorMem mark is held; the returned `bytes`
    /// bytes, aligned to `align`, are uninitialized and valid only until that mark is popped.
    unsafe fn push(&self, bytes: usize, align: i32, kind: u32) -> Result<*mut u8, RenderError>;
}

unsafe fn core_transform<O: CoreClipBspOps>(
    ops: &O,
    _frame: *const FSceneNode,
) -> Result<*mut FTransform, RenderError> {
    unsafe { Ok(ops.push(size_of::<FTransform>(), crate::span::DEFAULT_ALIGNMENT as i32, 2)?.cast()) }
}

unsafe fn core_project(output: *mut FTransform, frame: *const FSceneNode, point: FVector) {
    unsafe {
        ptr::addr_of_mut!((*output).point).write(point);
        crate::particle_shard::project_raw(output, point, &particle_frame(&*frame));
    }
}

unsafe fn core_pipe(output: *mut FTransform, frame: *const FSceneNode, input: FVector) {
    unsafe {
        crate::particle_shard::pipe_raw(output, &*frame, input);
    }
}

unsafe fn core_clip<O: CoreClipBspOps>(
    ops: &O,
    frame: *const FSceneNode,
    dst: *mut *mut FTransform,
    src: *const *mut FTransform,
    count: i32,
    dots: *const f32,
    out_count: *mut i32,
) -> Result<(), RenderError> {
    let mut n = 0usize;
    for i in 0..count as usize {
        let j = if i == 0 { count as usize - 1 } else { i - 1 };
        let a = unsafe { *dots.add(j) };
        let b = unsafe { *dots.add(i) };
        if a >= 0.0 {
            unsafe {
                *dst.add(n) = *src.add(j);
            }
            n += 1;
        }
        if (a >= 0.0) != (b >= 0.0) {
            let transform = unsafe { core_transform(ops, frame)? };
            unsafe {
                *dst.add(n) = transform;
                let p = (*(*src.add(j))).point;
                let q = (*(*src.add(i))).point;
                let point = lerp_vector(a / (a - b), &p, &q);
                core_project(transform, frame, point);
            }
            n += 1;
        }
    }
    unsafe {
        *out_count = n as i32;
    }
    Ok(())
}

/// Source `URender::ClipBspSurf`, using pinned Rust model cache and Core VectorMem.
///
/// # Safety
/// All arrays and the six-row scratch buffer remain live through the next raster call.
pub unsafe fn clip_bsp_with<O: CoreClipBspOps>(
    ops: &O,
    input: &Hp2ScenePipelineHelperClipBsp,
    result: *mut *mut *mut FTransform,
    count: *mut i32,
) -> Result<(), RenderError> {
    unsafe {
        increment(input.num_transform);
        let mut all = 0u8;
        let mut reject = FVF_OUT_XMIN | FVF_OUT_XMAX | FVF_OUT_YMIN | FVF_OUT_YMAX;
        let mut n = input.count;
        for i in 0..n as usize {
            let index = (*input.vertices.add(i)).p_vertex as usize;
            if (*input.cache.add(index)).stamp != input.stamp {
                (*input.cache.add(index)).stamp = input.stamp;
                let p = core_transform(ops, input.frame)?;
                core_pipe(p, input.frame, *input.points.add(index));
                (*input.cache.add(index)).point = p;
                increment(input.num_points);
            }
            let p = (*input.cache.add(index)).point;
            *input.scratch.add(i) = p;
            reject &= (*p).flags;
            all |= (*p).flags;
        }
        if reject != 0 {
            *count = 0;
            return Ok(());
        }
        increment(input.num_clip);
        let mut src = input.scratch;
        let mut dots = [0.0f32; 24];
        for plane in 0..5usize {
            let bit = match plane {
                0 => FVF_OUT_XMIN,
                1 => FVF_OUT_XMAX,
                2 => FVF_OUT_YMIN,
                3 => FVF_OUT_YMAX,
                _ => 0,
            };
            if plane < 4 && all & bit == 0 {
                continue;
            }
            if plane == 4 && (*input.frame).near_clip.w == 0.0 {
                continue;
            }
            let mut negative = false;
            for (i, d) in dots.iter_mut().enumerate().take(n as usize) {
                let point = (*(*src.add(i))).point;
                let f = &*input.frame;
                *d = match plane {
                    0 => madd(f.prj_xm, point.z, point.x),
                    1 => madd(f.prj_xp, point.z, -point.x),
                    2 => madd(f.prj_ym, point.z, point.y),
                    3 => madd(f.prj_yp, point.z, -point.y),
                    _ => {
                        dot(point, FVector { x: f.near_clip.x, y: f.near_clip.y, z: f.near_clip.z })
                            - f.near_clip.w
                    }
                };
                negative |= *d < 0.0;
            }
            if plane == 4 && !negative {
                continue;
            }
            let dest = input.scratch.add((plane + 1) * input.capacity as usize);
            core_clip(ops, input.frame, dest, src, n, dots.as_ptr(), &mut n)?;
            if n == 0 {
                *count = 0;
                return Ok(());
            }
            src = dest;
        }
        *result = src;
        *count = n;
        Ok(())
    }
}
