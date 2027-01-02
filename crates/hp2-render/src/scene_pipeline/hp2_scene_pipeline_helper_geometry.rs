//! Scene helper geometry: outcodes, projection and clipping.

use crate::particle::{ParticleFrame, compute_outcode, madd};
use crate::softln::{REN_ORTH_XY, REN_ORTH_XZ, REN_ORTH_YZ, ScreenFrame, project};
use crate::state::MAX_FINAL_VERTICES;
const MAX_DECAL_CLIP_VERTICES: usize = MAX_FINAL_VERTICES + 8;
use hp2_abi::render_particle::FTransTexture;
use hp2_abi::render_scene::{FSavedPoly, FSceneNode, FScreenBounds};
use hp2_abi::render_span::FSpanBuffer;
use hp2_abi::{FCoords, FPlane, FVector};
use hp2_core::math;
use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Hp2ScenePipelineHelperBoundStats {
    pub inside: i32,
    pub behind: i32,
    pub outside: i32,
    pub occluded: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Hp2ScenePipelineHelperDecalMaterial {
    pub scale_glow: f32,
    pub ambient_glow: u8,
    pub draw_scale: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2ScenePipelineHelperDecalLeaves {
    pub context: *mut c_void,
    pub material:
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut Hp2ScenePipelineHelperDecalMaterial) -> i32,
    pub check_capacity: unsafe extern "C" fn(*mut c_void, i32) -> i32,
}
/// Typed decal leaves required by clipping; Core adapters retain their `CoreAccess` here.
pub trait DecalClipOps {
    /// Loads the source actor's scale/glow material fields.
    ///
    /// # Safety
    /// `decal` must be a live decal actor and `out` must point to a writable
    /// `Hp2ScenePipelineHelperDecalMaterial`.
    unsafe fn material(&self, decal: *mut c_void, out: *mut Hp2ScenePipelineHelperDecalMaterial) -> i32;
    /// Applies the source final-vertex capacity check.
    ///
    /// # Safety
    /// The decal leaf table and context backing this implementation must still be live,
    /// which holds only during the clip call that supplied them.
    unsafe fn check_capacity(&self, count: i32) -> i32;
}

struct NativeDecalClipOps(*const Hp2ScenePipelineHelperDecalLeaves);

impl DecalClipOps for NativeDecalClipOps {
    unsafe fn material(&self, decal: *mut c_void, out: *mut Hp2ScenePipelineHelperDecalMaterial) -> i32 {
        let leaves = unsafe { *self.0 };
        unsafe { (leaves.material)(leaves.context, decal, out) }
    }

    unsafe fn check_capacity(&self, count: i32) -> i32 {
        let leaves = unsafe { *self.0 };
        unsafe { (leaves.check_capacity)(leaves.context, count) }
    }
}

fn particle_frame(f: &FSceneNode) -> ParticleFrame {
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

fn clamp(value: f32, low: f32, high: f32) -> f32 {
    if value < low {
        low
    } else if value < high {
        value
    } else {
        high
    }
}

/// Native pointers have the same validity and aliasing requirements as the
/// original method. No SDK callbacks occur while these frame/span borrows live.
///
/// # Safety
/// `frame` and `box_coords` must point to valid values, `span` must be null or point to a
/// live `FSpanBuffer`, and `result` and `stats` must be writable for the call.
pub unsafe fn hp2_scene_pipeline_helper_bound_visible(
    frame: *const FSceneNode,
    box_coords: *const FCoords,
    span: *const FSpanBuffer,
    result: *mut FScreenBounds,
    rend_map: i32,
    stats: *mut Hp2ScenePipelineHelperBoundStats,
) -> i32 {
    unsafe {
        *stats = Hp2ScenePipelineHelperBoundStats::default();
        let f = &*frame;
        let b = *box_coords;
        if matches!(rend_map, REN_ORTH_XY | REN_ORTH_XZ | REN_ORTH_YZ) {
            let world = math::box_from_coords(&b);
            let screen = ScreenFrame {
                rend_map,
                coords: f.coords,
                zoom: f.zoom,
                fx2: f.fx2,
                fy2: f.fy2,
                proj_z: f.proj.z,
            };
            let low = project(&screen, world.min);
            (*result).min_x = low.screen_x;
            (*result).min_y = low.screen_y;
            let high = project(&screen, world.max);
            (*result).max_x = high.screen_x;
            (*result).max_y = high.screen_y;
            if (*result).min_x > (*result).max_x {
                std::ptr::swap(
                    std::ptr::addr_of_mut!((*result).min_x),
                    std::ptr::addr_of_mut!((*result).max_x),
                );
            }
            if (*result).min_y > (*result).max_y {
                std::ptr::swap(
                    std::ptr::addr_of_mut!((*result).min_y),
                    std::ptr::addr_of_mut!((*result).max_y),
                );
            }
            // Orthographic projection deliberately leaves MinZ/MaxZ alone.
            return ((*result).max_x > 0.0
                && (*result).max_y > 0.0
                && (*result).min_x < f.fx
                && (*result).min_y < f.fy) as i32;
        }

        let mut coords = math::coords_mul(f.coords, b);
        coords.origin = math::vector_shift(f.coords.origin, math::coords_inverse(&b));
        let origin = coords.origin;
        if origin.x >= 0.0
            && origin.x <= 1.0
            && origin.y >= 0.0
            && origin.y <= 1.0
            && origin.z >= 0.0
            && origin.z <= 1.0
        {
            *result =
                FScreenBounds { min_x: 0.0, min_y: 0.0, max_x: f.fx, max_y: f.fy, min_z: 0.0, max_z: 1.0e20 };
            (*stats).inside = 1;
            return 1;
        }
        let z0 = math::vector_mul(math::vector_neg(origin), coords.z_axis);
        let z1 = math::vector_add(z0, coords.z_axis);
        if z0.x < 0.0 && z0.y < 0.0 && z0.z < 0.0 && z1.x < 0.0 && z1.y < 0.0 && z1.z < 0.0 {
            (*stats).behind = 1;
            return 0;
        }
        let x0 = math::vector_mul(math::vector_neg(origin), coords.x_axis);
        let y0 = math::vector_mul(math::vector_neg(origin), coords.y_axis);
        let xs = [x0, math::vector_add(x0, coords.x_axis)];
        let ys = [y0, math::vector_add(y0, coords.y_axis)];
        let zs = [z0, z1];
        let zero = FVector { x: 0.0, y: 0.0, z: 0.0 };
        let mut points = [zero; 8];
        let mut min_z = 0.0;
        let mut max_z = 0.0;
        let mut out_code = 15u8;
        let mut all_codes = 0u8;
        let projection = particle_frame(f);
        for (n, point) in points.iter_mut().enumerate() {
            let i = n & 1;
            let j = (n >> 1) & 1;
            let k = (n >> 2) & 1;
            point.z = (zs[i].x + zs[j].y) + zs[k].z;
            if n == 0 || point.z < min_z {
                min_z = point.z;
            }
            if n == 0 || point.z > max_z {
                max_z = point.z;
            }
            point.x = (xs[i].x + xs[j].y) + xs[k].z;
            point.y = (ys[i].x + ys[j].y) + ys[k].z;
            let code = compute_outcode(&projection, point) >> 2;
            out_code &= code;
            all_codes |= code;
        }
        if out_code != 0 {
            (*stats).outside = 1;
            return 0;
        }
        // appFloor is the target's truncating float-to-INT conversion.
        let rz = f.proj.z / points[0].z;
        let mut min_x = madd(points[0].x, rz, f.fx2) as i32;
        let mut max_x = min_x;
        let mut min_y = madd(points[0].y, rz, f.fy2) as i32;
        let mut max_y = min_y;
        if all_codes & 1 != 0 {
            min_x = 0;
        }
        if all_codes & 2 != 0 {
            max_x = f.x;
        }
        if all_codes & 4 != 0 {
            min_y = 0;
        }
        if all_codes & 8 != 0 {
            max_y = f.y;
        }
        for point in &points[1..] {
            let rz = f.proj.z / point.z;
            let x = madd(point.x, rz, f.fx2) as i32;
            let y = madd(point.y, rz, f.fy2) as i32;
            if x < min_x {
                min_x = x;
            } else if x > max_x {
                max_x = x;
            }
            if y < min_y {
                min_y = y;
            } else if y > max_y {
                max_y = y;
            }
        }
        *result = FScreenBounds {
            min_x: min_x.max(0) as f32,
            min_y: min_y.max(0) as f32,
            max_x: max_x.min(f.x) as f32,
            max_y: max_y.min(f.y) as f32,
            min_z: if min_z >= 0.0 { min_z } else { 0.0 },
            max_z,
        };
        if span.is_null() || crate::span::box_is_visible(&*span, min_x, min_y, max_x, max_y) != 0 {
            1
        } else {
            (*stats).occluded = 1;
            0
        }
    }
}

// Storage and pointer-array lifetime remain the native method's static
// lifetime. Geometry scratch is local, with no allocation or callback borrow.
/// Clips a decal using typed Rust-owned source leaves.
///
/// # Safety
/// All pointers must satisfy the native helper's live-storage and aliasing requirements.
#[expect(clippy::too_many_arguments, reason = "mirrors the native URender ClipDecal helper parameter list")]
pub unsafe fn hp2_scene_pipeline_helper_clip_decal_with(
    ops: &impl DecalClipOps,
    frame: *const FSceneNode,
    decal: *mut c_void,
    vertices: *const FVector,
    surf_normal: *const FVector,
    surf_base: *const FVector,
    poly: *const FSavedPoly,
    storage: *mut FTransTexture,
    pointers: *mut *mut FTransTexture,
    decal_points: *mut *mut *mut FTransTexture,
    num_pts: *mut i32,
) -> i32 {
    unsafe {
        let normal = *surf_normal;
        let base = *surf_base;
        *num_pts = 4;
        let adj = math::vector_normalize_inline(normal).1;
        let zero = FVector { x: 0.0, y: 0.0, z: 0.0 };
        let mut points = [zero; MAX_DECAL_CLIP_VERTICES];
        let mut poly_points = [zero; MAX_DECAL_CLIP_VERTICES];
        let mut dots = [0.0; MAX_DECAL_CLIP_VERTICES];
        for (i, point) in points.iter_mut().enumerate().take(4) {
            *point = math::vector_add(math::vector_add(*vertices.add(i), base), adj);
        }
        let poly_count = (*poly).num_pts as usize;
        if poly_count > MAX_DECAL_CLIP_VERTICES {
            return -1;
        }
        let poly_ptrs = std::ptr::addr_of!((*poly).pts).cast::<*mut hp2_abi::render_particle::FTransform>();
        for (i, poly_point) in poly_points.iter_mut().enumerate().take(poly_count) {
            *poly_point = math::vector_transform_point((**poly_ptrs.add(i)).point, (*frame).uncoords);
        }
        let mut count = 4usize;
        let mut prev = poly_count.wrapping_sub(1);
        for i in 0..poly_count {
            let normal = math::vector_cross(
                math::vector_sub(poly_points[prev], poly_points[i]),
                math::vector_sub((*frame).coords.origin, poly_points[i]),
            );
            let plane =
                FPlane { x: normal.x, y: normal.y, z: normal.z, w: math::vector_dot(poly_points[i], normal) };
            for j in 0..count {
                dots[j] = math::plane_dot(plane, points[j]);
            }
            let mut j = 0;
            while j < count {
                let n = if j + 1 == count { 0 } else { j + 1 };
                if (dots[j] > 0.0 && dots[n] < 0.0) || (dots[j] < 0.0 && dots[n] > 0.0) {
                    if count >= MAX_DECAL_CLIP_VERTICES {
                        return -1;
                    }
                    let point = math::line_plane(points[j], points[n], plane);
                    if j < count - 1 {
                        dots.copy_within(j + 1..count, j + 2);
                        points.copy_within(j + 1..count, j + 2);
                    }
                    points[j + 1] = point;
                    dots[j + 1] = 0.0;
                    count += 1;
                    *num_pts = count as i32;
                    j += 1;
                    if count >= MAX_FINAL_VERTICES && { ops.check_capacity(count as i32) } == 0 {
                        return -1;
                    }
                }
                j += 1;
            }
            let mut j = 0;
            while j < count {
                if dots[j] < 0.0 {
                    dots.copy_within(j + 1..count, j);
                    points.copy_within(j + 1..count, j);
                    count -= 1;
                    *num_pts = count as i32;
                } else {
                    j += 1;
                }
            }
            if count == 0 {
                return 0;
            }
            prev = i;
        }
        let mut material = Hp2ScenePipelineHelperDecalMaterial::default();
        if { ops.material(decal, &mut material) } == 0 {
            return -1;
        }
        let unlit = clamp(madd(material.scale_glow, 0.5, material.ambient_glow as f32 / 256.0), 0.0, 1.0);
        *decal_points = pointers;
        let projection = particle_frame(&*frame);
        for (i, world_point) in points.iter().enumerate().take(count) {
            let out = storage.add(i);
            *pointers.add(i) = out;
            let point = math::vector_transform_point(*world_point, (*frame).coords);
            let flags = compute_outcode(&projection, &point);
            (*out).transform.point = point;
            (*out).transform.flags = flags;
            crate::particle_shard::project(&mut (*out).transform, &projection);
            if flags != 0 {
                (*out).transform.screen_x = clamp((*out).transform.screen_x, 0.0, ((*frame).x - 1) as f32);
                (*out).transform.screen_y = clamp((*out).transform.screen_y, 0.0, ((*frame).y - 1) as f32);
            }
            let offset = math::vector_sub(math::vector_sub(*world_point, base), *vertices);
            let u = math::vector_sub(*vertices.add(1), *vertices);
            let v = math::vector_sub(*vertices.add(3), *vertices);
            (*out).u =
                math::vector_dot(offset, math::vector_div(u, math::vector_size(u))) / material.draw_scale;
            (*out).v =
                math::vector_dot(offset, math::vector_div(v, math::vector_size(v))) / material.draw_scale;
            (*out).light = FPlane { x: unlit, y: unlit, z: unlit, w: 0.0 };
            (*out).fog = FPlane { x: 0.0, y: 0.0, z: 0.0, w: 0.0 };
            // Normal and padding deliberately retain the native static contents.
        }
        count as i32
    }
}
/// Preserves the callback-table entrypoint for existing native hosts.
///
/// # Safety
/// All pointers and callback targets must remain valid for the duration of the call.
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the native URender ClipDecal callback-table entrypoint"
)]
pub unsafe fn hp2_scene_pipeline_helper_clip_decal(
    leaves: *const Hp2ScenePipelineHelperDecalLeaves,
    frame: *const FSceneNode,
    decal: *mut c_void,
    vertices: *const FVector,
    surf_normal: *const FVector,
    surf_base: *const FVector,
    poly: *const FSavedPoly,
    storage: *mut FTransTexture,
    pointers: *mut *mut FTransTexture,
    decal_points: *mut *mut *mut FTransTexture,
    num_pts: *mut i32,
) -> i32 {
    let ops = NativeDecalClipOps(leaves);
    unsafe {
        hp2_scene_pipeline_helper_clip_decal_with(
            &ops,
            frame,
            decal,
            vertices,
            surf_normal,
            surf_base,
            poly,
            storage,
            pointers,
            decal_points,
            num_pts,
        )
    }
}
