//! Scene traversal and frame orchestration over the pinned native scene layouts.
//! Native calls are fallible leaves. No reference into an engine array is held
//! across one of those calls; headers and linked-list successors are reread.
#![allow(unsafe_op_in_unsafe_fn)]
use crate::RenderError;
use hp2_abi::engine::generated::FMemStack;
use hp2_abi::render_particle::FTransform;
use hp2_abi::render_scene::*;
use hp2_abi::render_span::FSpanBuffer;
use hp2_abi::{FPlane, FVector};
use hp2_core::mem::{self, Hp2MemServices};
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{self, null_mut};

/// Existing core memory owner plus the native exception-history leaf.
#[repr(C)]
pub struct Hp2SceneStackServices {
    pub memory: *const Hp2MemServices,
    pub slow_checks: i32,
    /// Failure-only history: 0 PushBytes, 1 New<T>, 2 New1, 3 New2.
    pub allocation_failure: unsafe extern "C" fn(*mut c_void, i32, u32),
}

unsafe fn allocate_stack(
    services: &Hp2SceneStackServices,
    context: *mut c_void,
    stack: *mut c_void,
    bytes: usize,
    alignment: i32,
    kind: u32,
) -> Result<*mut u8, i32> {
    let size = match mem::checked_int_size(&*services.memory, bytes, 3) {
        Ok(size) => size,
        Err(status) => {
            (services.allocation_failure)(context, status, kind);
            return Err(status);
        }
    };
    push_stack(services, context, stack, size, alignment, kind)
}

unsafe fn push_stack(
    services: &Hp2SceneStackServices,
    context: *mut c_void,
    stack: *mut c_void,
    size: i32,
    alignment: i32,
    kind: u32,
) -> Result<*mut u8, i32> {
    let result = mem::push_bytes(
        &mut *stack.cast::<FMemStack>(),
        size,
        alignment,
        services.slow_checks != 0,
        c"UnMem.h",
        &*services.memory,
    );
    if let Err(status) = result {
        (services.allocation_failure)(context, status, kind);
    }
    result
}

#[repr(C)]
pub struct Hp2ScenePipelineArgs {
    pub integers: [i32; 8],
    pub values: [f32; 8],
    pub pointers: [*mut c_void; 8],
}
impl Default for Hp2ScenePipelineArgs {
    fn default() -> Self {
        Self { integers: [0; 8], values: [0.0; 8], pointers: [null_mut(); 8] }
    }
}
#[repr(C)]
pub struct Hp2ScenePipelineData {
    pub mem_stack: *mut c_void,
    pub dyn_mem_stack: *mut c_void,
    pub frame: *mut c_void,
    pub nodes: *mut c_void,
    pub surfs: *mut c_void,
    pub verts: *mut c_void,
    pub points: *mut c_void,
    pub leaves: *mut c_void,
    pub zones: *mut c_void,
    pub dynamics: *mut c_void,
    pub first_volumetric: *mut c_void,
    pub surf_lights: *mut c_void,
    pub leaf_lights: *mut c_void,
    pub dyn_light_surfs: *mut c_void,
    pub dyn_light_leaves: *mut c_void,
    pub num_dyn_light_surfs: *mut i32,
    pub num_dyn_light_leaves: *mut i32,
    pub max_surf_lights: *mut i32,
    pub max_leaf_lights: *mut i32,
    pub stamp: *mut u32,
    pub nodes_draw: *mut u32,
    pub polys_draw: *mut u32,
    pub actor: *mut c_void,
    pub view_target: *mut c_void,
    pub capabilities: u32,
    pub root_outside: i32,
    pub toggle: i32,
    pub frame_stamp: i32,
    pub behind_view: i32,
    pub extra_poly_flags: u32,
    pub time_seconds: f32,
    pub lumos_radius: f32,
    pub player_location: [f32; 3],
}
#[repr(C)]
pub struct Hp2ScenePipelineState {
    pub context: *mut c_void,
    pub invoke: unsafe extern "C" fn(*mut c_void, u32, *mut Hp2ScenePipelineArgs) -> i32,
    pub memory: Hp2SceneStackServices,
    pub data: Hp2ScenePipelineData,
}
const INV: u32 = 1;
const TRANSLUCENT: u32 = 4;
const NO_OCCLUDE: u32 = 0x47;
const BACKDROP: u32 = 0x80;
const TWO_SIDED: u32 = 0x100;
const NO_MERGE: u32 = 0x10000;
const PORTAL: u32 = 0x04000000;
const MIRROR: u32 = 0x08000000;
const OCCLUDE: u32 = 0x80000000;
const LUMOS: u32 = 0x00800040;
const LUMOS_ON: u32 = 0x00040000;
const EDITOR: u32 = 1;
const PLAYER_CTRL: u32 = 2;
const VOLUMETRIC: u32 = 4;
const FOG_MAPS: u32 = 8;
const FOG_ZONE: u32 = 16;
const SPAN: u32 = 32;
const SHINY: u32 = 64;
const BRUSH: u32 = 128;
const ZONES_VIEW: u32 = 256;
const PLAYER: u32 = 512;
const LUMOS_ACTIVE: u32 = 1024;
const LEGEND: u32 = 2048;
const LUMOS_ENABLED: u32 = 4096;

// The hardware draw for an unactivated disappearing surface is opaque and
// depth-writing. Do not let its marker's PF_Modulated bit disable BSP span
// occlusion or force the surface into the translucent bin.
fn occlusion_surface_flags(surface_flags: u32, effective_flags: u32, capabilities: u32) -> u32 {
    const APPEAR: u32 = 0x00200000;
    const MODULATED: u32 = 0x40;
    const OTHER_UNSAFE: u32 = (NO_OCCLUDE & !MODULATED) | 0x10000000 | BACKDROP | PORTAL | MIRROR;
    if capabilities & (PLAYER | LUMOS_ENABLED | EDITOR | SPAN) == PLAYER | LUMOS_ENABLED
        && surface_flags & LUMOS == LUMOS
        && (surface_flags | effective_flags) & (LUMOS_ON | APPEAR) == 0
        && (surface_flags | effective_flags) & OTHER_UNSAFE == 0
    {
        effective_flags & !MODULATED
    } else {
        effective_flags
    }
}

/// Source SDK operations used by both Native and canonical Core scene traversal.
#[derive(Clone, Copy, Debug)]
#[repr(u32)]
pub enum OcclusionOperation {
    Initialize = 0,
    InitializeDrawList = 1,
    ViewZone = 3,
    WarpInfo = 4,
    CreateChild = 5,
    InitializeSpan = 6,
    Clip = 7,
    Raster = 8,
    AllocateSpan = 9,
    CopySpan = 10,
    ReleaseSpan = 11,
    MergeSpan = 12,
    IsDynamic = 13,
    BoundVisible = 14,
    Filter = 15,
    PreRender = 16,
    LeafLighting = 17,
    SurfaceVisible = 18,
    ZoneActor = 19,
    TextureInfo = 20,
    SkyInfo = 21,
    Generate = 22,
    Link = 24,
    Radius = 25,
    ObjectIndex = 26,
    Statistics = 27,
    AllocateLights = 29,
    SetupDynamics = 30,
    OccludeBsp = 31,
    ActorLeaf = 32,
    OccludeFrame = 33,
    AllocateDynamics = 34,
    SizeApprox = 35,
    Snapshot = 36,
}

/// Fallible provider leaves; traversal never calls Native services directly.
pub trait OcclusionOps {
    /// # Safety
    /// The data and operation-specific packet pointers remain live for this call.
    unsafe fn call(
        &self,
        operation: OcclusionOperation,
        data: *mut Hp2ScenePipelineData,
        packet: &mut Hp2ScenePipelineArgs,
    ) -> Result<(), RenderError>;

    /// # Safety
    /// `stack` belongs to this provider and its enclosing frame mark is active.
    unsafe fn push(
        &self,
        stack: *mut c_void,
        bytes: usize,
        alignment: i32,
        kind: u32,
    ) -> Result<*mut u8, RenderError>;

    /// Preserves the source checked-size expression before allocation.
    ///
    /// # Safety
    /// The provider's backing state (for the native adapter, the `Hp2ScenePipelineState`
    /// and its memory services) must be live; a failure is reported to the engine's
    /// allocation-failure leaf before `Err` is returned.
    unsafe fn checked_size(&self, bytes: usize, kind: u32) -> Result<usize, RenderError>;
}

struct OcclusionContext<'a> {
    data: *mut Hp2ScenePipelineData,
    ops: &'a dyn OcclusionOps,
}

struct NativeOcclusionOps {
    state: *mut Hp2ScenePipelineState,
}

impl OcclusionOps for NativeOcclusionOps {
    unsafe fn call(
        &self,
        operation: OcclusionOperation,
        _data: *mut Hp2ScenePipelineData,
        packet: &mut Hp2ScenePipelineArgs,
    ) -> Result<(), RenderError> {
        let state = &*self.state;
        if (state.invoke)(state.context, operation as u32, packet) == 0 { Err(RenderError) } else { Ok(()) }
    }

    unsafe fn push(
        &self,
        stack: *mut c_void,
        bytes: usize,
        alignment: i32,
        kind: u32,
    ) -> Result<*mut u8, RenderError> {
        let state = &*self.state;
        allocate_stack(&state.memory, state.context, stack, bytes, alignment, kind).map_err(|_| RenderError)
    }

    unsafe fn checked_size(&self, bytes: usize, kind: u32) -> Result<usize, RenderError> {
        let state = &*self.state;
        match mem::checked_int_size(&*state.memory.memory, bytes, 3) {
            Ok(size) => Ok(size as usize),
            Err(status) => {
                (state.memory.allocation_failure)(state.context, status, kind);
                Err(RenderError)
            }
        }
    }
}

unsafe fn call(
    s: *mut OcclusionContext<'_>,
    op: OcclusionOperation,
    a: &mut Hp2ScenePipelineArgs,
) -> Result<(), RenderError> {
    (*s).ops.call(op, (*s).data, a)
}
unsafe fn array<T>(header: *mut c_void) -> *mut T {
    (*(header as *mut TArrayRaw)).data.cast()
}
unsafe fn count(header: *mut c_void) -> i32 {
    (*(header as *mut TArrayRaw)).array_num
}
unsafe fn node(s: *mut OcclusionContext<'_>, i: i32) -> *mut FBspNode {
    array::<FBspNode>((*(*s).data).nodes).add(i as usize)
}
unsafe fn surf(s: *mut OcclusionContext<'_>, i: i32) -> *mut FBspSurf {
    array::<FBspSurf>((*(*s).data).surfs).add(i as usize)
}
fn dot(p: FPlane, v: FVector) -> f32 {
    hp2_core::math::vector_dot(FVector { x: p.x, y: p.y, z: p.z }, v)
}
fn plane_dot(p: FPlane, v: FVector) -> f32 {
    hp2_core::math::plane_dot(p, v)
}
fn vector_dot(a: FVector, b: FVector) -> f32 {
    hp2_core::math::vector_dot(a, b)
}
fn cross(a: FVector, b: FVector) -> FVector {
    hp2_core::math::vector_cross(a, b)
}
fn outside(n: FBspNode, side: usize, was: i32) -> i32 {
    let csg = n.num_vertices > 0 && n.node_flags & 0x21 == 0;
    if side != 0 { (was != 0 || csg) as i32 } else { (was != 0 && !csg) as i32 }
}
fn child(n: FBspNode, side: usize) -> i32 {
    if side == 0 { n.i_back } else { n.i_front }
}
unsafe fn stat(s: *mut OcclusionContext<'_>, event: i32, value: i32) -> Result<(), RenderError> {
    let mut a = Hp2ScenePipelineArgs::default();
    a.integers[0] = event;
    a.integers[1] = value;
    call(s, OcclusionOperation::Statistics, &mut a)
}
unsafe fn is_dynamic(s: *mut OcclusionContext<'_>, index: i32) -> Result<bool, RenderError> {
    if (*(*s).data).capabilities & BRUSH == 0 {
        return Ok(false);
    }
    let mut a = Hp2ScenePipelineArgs::default();
    a.integers[0] = index;
    call(s, OcclusionOperation::IsDynamic, &mut a)?;
    Ok(a.integers[0] != 0)
}
unsafe fn alloc_draw(
    s: *mut OcclusionContext<'_>,
    temporary: bool,
) -> Result<*mut FBspDrawList, RenderError> {
    let p = (*s)
        .ops
        .push(
            if temporary { (*(*s).data).mem_stack } else { (*(*s).data).dyn_mem_stack },
            size_of::<FBspDrawList>(),
            crate::span::DEFAULT_ALIGNMENT as i32,
            if temporary { 2 } else { 1 },
        )?
        .cast::<FBspDrawList>();
    if temporary {
        let mut a = Hp2ScenePipelineArgs::default();
        a.pointers[0] = p.cast();
        call(s, OcclusionOperation::InitializeDrawList, &mut a)?;
    }
    Ok(p)
}
unsafe fn zone_actor(s: *mut OcclusionContext<'_>, zone: i32) -> Result<*mut c_void, RenderError> {
    let mut a = Hp2ScenePipelineArgs::default();
    a.integers[0] = zone;
    call(s, OcclusionOperation::ZoneActor, &mut a)?;
    Ok(a.pointers[0])
}
unsafe fn release(s: *mut OcclusionContext<'_>, span: *mut FSpanBuffer) -> Result<(), RenderError> {
    let mut a = Hp2ScenePipelineArgs::default();
    a.pointers[0] = span.cast();
    call(s, OcclusionOperation::ReleaseSpan, &mut a)
}
unsafe fn merge_span(
    s: *mut OcclusionContext<'_>,
    dst: *mut FSpanBuffer,
    src: *mut FSpanBuffer,
    copy: bool,
) -> Result<(), RenderError> {
    let mut a = Hp2ScenePipelineArgs::default();
    a.pointers[0] = dst.cast();
    a.pointers[1] = src.cast();
    a.integers[0] = copy as i32;
    call(s, OcclusionOperation::MergeSpan, &mut a)
}
unsafe fn leaf_dynamics(
    s: *mut OcclusionContext<'_>,
    index: i32,
    side: usize,
    was: i32,
    zones: *mut FSpanBuffer,
    mask: u8,
    volumetric: bool,
) -> Result<(), RenderError> {
    let mut n = *node(s, index);
    if volumetric && n.i_leaf[side] != -1 {
        let mut a = Hp2ScenePipelineArgs::default();
        a.integers[0] = n.i_leaf[side];
        call(s, OcclusionOperation::LeafLighting, &mut a)?;
        n = *node(s, index);
    }
    let span = zones.add((n.i_zone[side] & mask) as usize);
    if (*span).valid_lines != 0 && (outside(n, side, was) != 0 || (*(*s).data).toggle != 0) {
        let mut item =
            (*array::<FDynamicsCache>((*(*s).data).dynamics).add(index as usize)).dynamics[1 - side];
        while !item.is_null() {
            let mut a = Hp2ScenePipelineArgs::default();
            a.pointers[0] = item.cast();
            a.pointers[1] = span.cast();
            a.integers[0] = index;
            call(s, OcclusionOperation::PreRender, &mut a)?;
            item = (*item).filter_next;
        }
    }
    Ok(())
}
#[repr(C)]
#[derive(Clone, Copy)]
struct NodeStack {
    node: i32,
    far: i32,
    far_outside: i32,
    outside: i32,
    pass: i32,
    next: *mut NodeStack,
}
unsafe fn stack(s: *mut OcclusionContext<'_>, next: *mut NodeStack) -> Result<*mut NodeStack, RenderError> {
    let p = (*s)
        .ops
        .push((*(*s).data).mem_stack, size_of::<NodeStack>(), crate::span::DEFAULT_ALIGNMENT as i32, 1)?
        .cast::<NodeStack>();
    (*p).next = next;
    Ok(p)
}
unsafe fn add_child(
    s: *mut OcclusionContext<'_>,
    kind: i32,
    span: *mut FSpanBuffer,
    object: *mut c_void,
    index: i32,
    zone: i32,
    front: usize,
    bounds: &mut FScreenBounds,
) -> Result<(), RenderError> {
    let mut a = Hp2ScenePipelineArgs::default();
    a.integers[0] = kind;
    a.integers[1] = index;
    a.integers[2] = zone;
    a.integers[3] = front as i32;
    a.pointers[0] = span.cast();
    a.pointers[1] = object;
    a.pointers[2] = if (*(*s).data).toggle != 0 { null_mut() } else { bounds as *mut _ as *mut c_void };
    a.values[0] = if front != 0 { -1.0 } else { 1.0 };
    call(s, OcclusionOperation::CreateChild, &mut a)
}
unsafe fn volume_visible(
    s: *mut OcclusionContext<'_>,
    link: *mut FVolActorLink,
    edges: &[FVector],
) -> Result<bool, RenderError> {
    for edge in edges {
        let location = (*link).location;
        let mut a = Hp2ScenePipelineArgs::default();
        a.pointers[0] = (*link).actor;
        call(s, OcclusionOperation::Radius, &mut a)?;
        if vector_dot(location, *edge) > a.values[0] {
            return Ok(false);
        }
    }
    Ok(true)
}
unsafe fn link_volume(
    s: *mut OcclusionContext<'_>,
    draw: *mut FBspDrawList,
    actor: *mut c_void,
) -> Result<(), RenderError> {
    let mut a = Hp2ScenePipelineArgs::default();
    a.pointers[0] = actor;
    a.pointers[1] = (*draw).volumetrics.cast();
    a.pointers[2] = (*s)
        .ops
        .push((*(*s).data).dyn_mem_stack, size_of::<FActorLink>(), crate::span::DEFAULT_ALIGNMENT as i32, 2)?
        .cast();
    call(s, OcclusionOperation::Link, &mut a)?;
    (*draw).volumetrics = a.pointers[0].cast();
    Ok(())
}
unsafe fn save_poly(
    s: *mut OcclusionContext<'_>,
    draw: *mut FBspDrawList,
    index: i32,
    pts: *mut *mut FTransform,
    num: i32,
    next: *mut FSavedPoly,
) -> Result<(), RenderError> {
    let bytes =
        size_of::<FSavedPoly>().wrapping_add((num as usize).wrapping_mul(size_of::<*mut FTransform>()));
    // The outer checked-size expression precedes New<BYTE>'s own guard.
    let bytes = (*s).ops.checked_size(bytes, 0)?;
    let saved = (*s)
        .ops
        .push((*(*s).data).dyn_mem_stack, bytes, crate::span::DEFAULT_ALIGNMENT as i32, 1)?
        .cast::<FSavedPoly>();
    (*saved).next = next;
    (*saved).i_node = index;
    (*saved).num_pts = num;
    ptr::copy_nonoverlapping(pts, ptr::addr_of_mut!((*saved).pts).cast::<*mut FTransform>(), num as usize);
    (*draw).polys = saved;
    Ok(())
}

/// The engine owns every pointer reachable from `s` for this synchronous call.
/// A zero result means a native leaf failed; the native guard rethrows its first exception.
///
/// # Safety
/// `s` must point to a valid `Hp2ScenePipelineState` used by no one else during the call:
/// its `data` frame, model arrays and memory stacks, and its `invoke`/memory callbacks
/// with their `context`, must stay live for the whole synchronous traversal.
pub unsafe fn occlude_bsp(s: *mut Hp2ScenePipelineState) -> i32 {
    let ops = NativeOcclusionOps { state: s };
    occlude_bsp_with(ptr::addr_of_mut!((*s).data), &ops).is_ok() as i32
}

/// Runs the source BSP traversal with the caller's typed provider.
///
/// # Safety
/// Every pointer in `data` stays live for the synchronous traversal.
pub unsafe fn occlude_bsp_with(
    data: *mut Hp2ScenePipelineData,
    ops: &dyn OcclusionOps,
) -> Result<(), RenderError> {
    let mut context = OcclusionContext { data, ops };
    occlude_bsp_inner(&mut context)
}

unsafe fn occlude_bsp_inner(s: *mut OcclusionContext<'_>) -> Result<(), RenderError> {
    if count((*(*s).data).nodes) == 0 {
        return Ok(());
    }
    stat(s, 0, 0)?;
    let mut a = Hp2ScenePipelineArgs::default();
    a.pointers[0] = (*s).data.cast();
    call(s, OcclusionOperation::Snapshot, &mut a)?;
    // Iterator initialization (not traversal) selects the first editor sky actor.
    let mut editor_sky = null_mut();
    if (*(*s).data).capabilities & EDITOR != 0 {
        call(s, OcclusionOperation::SkyInfo, &mut a)?;
        editor_sky = a.pointers[0];
    }
    call(s, OcclusionOperation::AllocateDynamics, &mut a)?;
    *(*(*s).data).stamp = (*(*(*s).data).stamp).wrapping_add(1);
    let frame = (*(*s).data).frame.cast::<FSceneNode>();
    let mut temporary = alloc_draw(s, true)?;
    let list_count = count((*(*s).data).surfs);
    let all = (*s)
        .ops
        .push(
            (*(*s).data).mem_stack,
            (list_count as usize).wrapping_mul(size_of::<*mut FBspDrawList>()),
            crate::span::DEFAULT_ALIGNMENT as i32,
            3,
        )?
        .cast::<*mut FBspDrawList>();
    ptr::write_bytes(
        all.cast::<u8>(),
        0,
        ((list_count as usize).wrapping_mul(size_of::<*mut FBspDrawList>()) as i32) as usize,
    );
    let origin = (*frame).coords.origin;
    let mut view_zone = (*frame).zone_number;
    if (*(*s).data).capabilities & PLAYER != 0 {
        a.integers[0] = view_zone;
        call(s, OcclusionOperation::ViewZone, &mut a)?;
        view_zone = a.integers[0];
    }
    view_zone = view_zone as u8 as i32;
    let mask = if view_zone != 0 { 255 } else { 0 };
    let mut active = [0u8; 64];
    active[0] = view_zone as u8;
    let mut active_count = 1usize;
    let mut active_mask = 1u64 << (view_zone as u32);
    let volumetric =
        (*(*s).data).capabilities & (VOLUMETRIC | FOG_MAPS | FOG_ZONE) == (VOLUMETRIC | FOG_MAPS | FOG_ZONE);
    let poly_mask = if (*(*s).data).capabilities & PLAYER_CTRL != 0 { !0 } else { !INV };
    *(*(*s).data).first_volumetric.cast::<*mut FVolActorLink>() = null_mut();
    call(s, OcclusionOperation::Initialize, &mut a)?;
    (*((*(*s).data).zones.cast::<FZoneProperties>().add(view_zone as usize))).last_render_time =
        (*(*s).data).time_seconds;
    a.pointers[0] = (*((*(*s).data).zones.cast::<FZoneProperties>().add(view_zone as usize))).zone_actor;
    call(s, OcclusionOperation::WarpInfo, &mut a)?;
    if a.integers[0] != 0 && !a.pointers[1].is_null() && !a.pointers[2].is_null() {
        let mut bounds = FScreenBounds::default();
        add_child(s, 0, (*frame).span, a.pointers[0], -1, 0, 0, &mut bounds)?;
        stat(s, 1, 0)?;
        return Ok(());
    }
    let mut zones: [FSpanBuffer; 64] = std::mem::zeroed();
    for zone in &mut zones {
        a.pointers[0] = zone as *mut _ as *mut c_void;
        call(s, OcclusionOperation::InitializeSpan, &mut a)?;
    }
    zones[view_zone as usize] = ptr::read((*frame).span);
    let mut top = stack(s, null_mut())?;
    let mut index = 0;
    let mut was = (*(*s).data).root_outside;
    let mut pass = 0;
    if (*(*s).data).capabilities & (LUMOS_ENABLED | LUMOS_ACTIVE | EDITOR) == LUMOS_ENABLED | LUMOS_ACTIVE {
        for i in 0..count((*(*s).data).nodes) {
            let n = *node(s, i);
            if n.zone_mask & (1u64 << (view_zone as u32)) == 0 {
                continue;
            }
            let flags = (*surf(s, n.i_surf)).poly_flags | (*(*s).data).extra_poly_flags;
            if flags & LUMOS != 0 && flags & LUMOS_ON == 0 {
                for j in 0..n.num_vertices as usize {
                    let vertex =
                        (*array::<FVert>((*(*s).data).verts).add(n.i_vert_pool as usize + j)).p_vertex;
                    let point = *array::<FVector>((*(*s).data).points).add(vertex as usize);
                    a.values[0] = point.x - (*(*s).data).player_location[0];
                    a.values[1] = point.y - (*(*s).data).player_location[1];
                    a.values[2] = point.z - (*(*s).data).player_location[2];
                    call(s, OcclusionOperation::SizeApprox, &mut a)?;
                    if a.values[0] < (*(*s).data).lumos_radius {
                        (*surf(s, n.i_surf)).poly_flags |= LUMOS_ON;
                        break;
                    }
                }
            }
        }
    }
    'traverse: loop {
        let mut n = *node(s, index);
        let mut pop = false;
        if pass == 0 {
            if view_zone != 0 && n.zone_mask & active_mask == 0 && !is_dynamic(s, n.i_surf)? {
                stat(s, 2, 0)?;
                pop = true;
            }
            if !pop {
                let flags = (*surf(s, n.i_surf)).poly_flags | (*(*s).data).extra_poly_flags;
                let reject_bounds = (*(*s).data).capabilities & LEGEND == 0 || flags & 0x00200000 == 0;
                if reject_bounds
                    && n.i_render_bound != -1
                    && !is_dynamic(s, n.i_surf)?
                    && (n.node_flags & 0x10 != 0 || (index ^ (*(*s).data).frame_stamp) & 15 == 0)
                {
                    (*node(s, index)).node_flags &= !0x10;
                    let mut bounds = FScreenBounds::default();
                    a.integers[0] = n.i_render_bound;
                    a.pointers[0] = if view_zone != 0 { null_mut() } else { zones.as_mut_ptr().cast() };
                    a.pointers[1] = &mut bounds as *mut _ as *mut c_void;
                    call(s, OcclusionOperation::BoundVisible, &mut a)?;
                    if a.integers[0] == 0 {
                        (*node(s, index)).node_flags |= 0x10;
                        pop = true;
                    } else if view_zone != 0 {
                        let mut visible = false;
                        for &z in &active[..active_count] {
                            if (*node(s, index)).zone_mask & (1u64 << z) != 0
                                && crate::span::box_is_visible(
                                    &zones[z as usize],
                                    bounds.min_x as i32,
                                    bounds.min_y as i32,
                                    bounds.max_x as i32,
                                    bounds.max_y as i32,
                                ) != 0
                            {
                                visible = true;
                                break;
                            }
                        }
                        if !visible {
                            stat(s, 3, 0)?;
                            (*node(s, index)).node_flags |= 0x10;
                            pop = true;
                        }
                    }
                }
            }
            if !pop {
                stat(s, 4, 0)?;
                let mut item =
                    (*array::<FDynamicsCache>((*(*s).data).dynamics).add(index as usize)).dynamics[0];
                while !item.is_null() {
                    a.pointers[0] = item.cast();
                    a.integers[0] = index;
                    a.integers[1] = was;
                    call(s, OcclusionOperation::Filter, &mut a)?;
                    item = (*item).filter_next;
                }
                stat(s, 5, 0)?;
                n = *node(s, index);
                let front = (plane_dot(n.plane, origin) > 0.0) as usize;
                (*top).far = child(n, 1 - front);
                (*top).far_outside = outside(n, 1 - front, was);
                if child(n, front) != -1 {
                    (*top).node = index;
                    (*top).outside = was;
                    (*top).pass = 1;
                    top = stack(s, top)?;
                    index = child(n, front);
                    was = outside(n, front, was);
                    pass = 0;
                    continue;
                }
                pass = 1;
            }
        }
        if !pop && pass == 1 {
            n = *node(s, index);
            if view_zone != 0 && n.zone_mask & active_mask == 0 && !is_dynamic(s, n.i_surf)? {
                stat(s, 2, 0)?;
                pop = true;
            }
            if !pop {
                let original = index;
                let front = (plane_dot(n.plane, origin) > 0.0) as usize;
                leaf_dynamics(s, index, front, was, zones.as_mut_ptr(), mask, volumetric)?;
                let sign = if front != 0 { 1.0 } else { -1.0 };
                let plane = (*node(s, index)).plane;
                if (*frame).view_sides.iter().all(|v| sign * dot(plane, *v) > 0.0) {
                    pop = true;
                }
                if !pop {
                    loop {
                        n = *node(s, index);
                        let distance = plane_dot(n.plane, origin);
                        let front = (distance > 0.0) as usize;
                        let mut flags = (*surf(s, n.i_surf)).poly_flags | (*(*s).data).extra_poly_flags;
                        'polygon: {
                            if front == 0 && distance < -1.0 && flags & (TWO_SIDED | PORTAL) == 0 {
                                break 'polygon;
                            }
                            if flags & PORTAL != 0 && view_zone == 0 {
                                break 'polygon;
                            }
                            if (*(*s).data).capabilities & PLAYER != 0 {
                                a.integers[0] = index;
                                a.integers[1] = front as i32;
                                call(s, OcclusionOperation::SurfaceVisible, &mut a)?;
                                if a.integers[0] == 0 {
                                    break 'polygon;
                                }
                            }
                            n = *node(s, index);
                            let mut zone = n.i_zone[front] & mask;
                            if (*(*s).data).capabilities & LEGEND != 0 && flags & 0x10 != 0 {
                                zone = view_zone as u8;
                            }
                            let span = &mut zones[zone as usize] as *mut FSpanBuffer;
                            if (*span).valid_lines <= 0 {
                                break 'polygon;
                            }
                            a.integers[0] = index;
                            call(s, OcclusionOperation::Clip, &mut a)?;
                            let num = a.integers[0];
                            let pts = a.pointers[0].cast::<*mut FTransform>();
                            if num == 0 {
                                break 'polygon;
                            }
                            if (front == 0 && flags & (TWO_SIDED | PORTAL) != 0) ^ ((*frame).mirror == -1.0) {
                                for i in 0..num / 2 {
                                    ptr::swap(pts.add(i as usize), pts.add((num - i - 1) as usize));
                                }
                            }
                            a.pointers[0] = pts.cast();
                            a.pointers[1] =
                                if (*node(s, index)).node_flags & 8 != 0 { span.cast() } else { null_mut() };
                            a.integers[0] = num;
                            call(s, OcclusionOperation::Raster, &mut a)?;
                            if a.integers[0] == 0 {
                                break 'polygon;
                            }
                            let mut bounds = FScreenBounds {
                                min_y: a.integers[1] as f32,
                                max_y: a.integers[2] as f32,
                                min_x: a.integers[3] as f32,
                                max_x: a.integers[4] as f32,
                                ..Default::default()
                            };
                            let texture = (*surf(s, n.i_surf)).texture;
                            if !texture.is_null() {
                                a.pointers[0] = texture;
                                call(s, OcclusionOperation::TextureInfo, &mut a)?;
                                flags |= a.integers[0] as u32;
                            }
                            flags &= poly_mask;
                            let occlusion_flags = occlusion_surface_flags(
                                (*surf(s, n.i_surf)).poly_flags,
                                flags,
                                (*(*s).data).capabilities,
                            );
                            let mut merge = null_mut::<FBspDrawList>();
                            if occlusion_flags & (NO_OCCLUDE | NO_MERGE | PORTAL) == 0 {
                                let actor = zone_actor(s, n.i_zone[front] as i32)?;
                                merge = *all.add(n.i_surf as usize);
                                while !merge.is_null() && (*merge).zone != actor {
                                    merge = (*merge).surf_next;
                                }
                            }
                            let temp_span = ptr::addr_of_mut!((*temporary).span);
                            a.pointers[0] = temp_span.cast();
                            a.integers[0] =
                                (!merge.is_null() || (*(*s).data).capabilities & SPAN == 0) as i32;
                            call(s, OcclusionOperation::AllocateSpan, &mut a)?;
                            a.pointers[0] = temp_span.cast();
                            a.pointers[1] = span.cast();
                            a.integers[0] = (occlusion_flags & NO_OCCLUDE == 0
                                || flags & (PORTAL | INV) == PORTAL | INV
                                || flags & MIRROR != 0) as i32;
                            call(s, OcclusionOperation::CopySpan, &mut a)?;
                            if a.integers[0] == 0 {
                                (*node(s, index)).node_flags |= 8;
                                release(s, temp_span)?;
                                break 'polygon;
                            }
                            let mut bin = 1 + (occlusion_flags & NO_OCCLUDE != 0) as usize;
                            let mut draw = false;
                            let mut sky = null_mut();
                            if flags & BACKDROP != 0 {
                                if (*(*s).data).capabilities & EDITOR != 0 {
                                    sky = editor_sky;
                                } else {
                                    a.integers[0] = zone as i32;
                                    a.integers[1] = 1;
                                    call(s, OcclusionOperation::SkyInfo, &mut a)?;
                                    sky = a.pointers[0];
                                }
                            }
                            if flags & BACKDROP != 0
                                && !sky.is_null()
                                && (*frame).recursion < 3
                                && (*(*s).data).capabilities & PLAYER_CTRL != 0
                            {
                                add_child(s, 1, temp_span, sky, index, zone as i32, front, &mut bounds)?;
                            } else if flags & MIRROR != 0
                                && (*frame).recursion < 3
                                && (*(*s).data).capabilities & PLAYER_CTRL != 0
                            {
                                if flags & TRANSLUCENT != 0 && (*(*s).data).capabilities & SHINY == 0 {
                                    flags = (flags & !TRANSLUCENT) | OCCLUDE;
                                    bin = 1;
                                    draw = true;
                                } else {
                                    add_child(
                                        s,
                                        2,
                                        temp_span,
                                        null_mut(),
                                        index,
                                        zone as i32,
                                        front,
                                        &mut bounds,
                                    )?;
                                    bin = 0;
                                    if flags & NO_OCCLUDE == 0 {
                                        if (*(*s).data).capabilities & SPAN != 0 {
                                            break 'polygon;
                                        }
                                        flags |= INV;
                                    }
                                    flags |= OCCLUDE;
                                    draw = true;
                                }
                            } else if flags & PORTAL != 0
                                && ((*(*s).data).capabilities & ZONES_VIEW == 0 || flags & NO_OCCLUDE != 0)
                            {
                                let render = flags & INV == 0;
                                let opposite = (*node(s, index)).i_zone[1 - front] & mask;
                                if opposite != 0 && flags & NO_OCCLUDE != 0 {
                                    a.pointers[0] = (*(*(*s).data)
                                        .zones
                                        .cast::<FZoneProperties>()
                                        .add(opposite as usize))
                                    .zone_actor;
                                    call(s, OcclusionOperation::WarpInfo, &mut a)?;
                                    let warp = a.pointers[0];
                                    let mut normal = a.integers[0] == 0 || (*frame).recursion >= 3;
                                    if !normal && (a.pointers[1].is_null() || a.pointers[2].is_null()) {
                                        a.pointers[0] = warp;
                                        call(s, OcclusionOperation::Generate, &mut a)?;
                                        a.pointers[0] = warp;
                                        call(s, OcclusionOperation::WarpInfo, &mut a)?;
                                        normal = a.pointers[1].is_null() || a.pointers[2].is_null();
                                    }
                                    if normal {
                                        let old = active_mask;
                                        active_mask |= 1u64 << opposite;
                                        if active_mask != old {
                                            active[active_count] = opposite;
                                            active_count += 1;
                                        }
                                        merge_span(s, &mut zones[opposite as usize], temp_span, render)?;
                                        (*(*(*s).data)
                                            .zones
                                            .cast::<FZoneProperties>()
                                            .add(opposite as usize))
                                        .last_render_time = (*(*s).data).time_seconds;
                                    } else {
                                        add_child(
                                            s,
                                            3,
                                            temp_span,
                                            warp,
                                            index,
                                            zone as i32,
                                            front,
                                            &mut bounds,
                                        )?;
                                        bin = 0;
                                        if flags & INV != 0 && (*(*s).data).capabilities & SPAN != 0 {
                                            break 'polygon;
                                        }
                                        flags |= OCCLUDE;
                                        draw = true;
                                    }
                                }
                                if !draw && render {
                                    merge = null_mut();
                                    draw = true;
                                }
                            } else if flags & INV == 0 {
                                draw = true;
                            }
                            if draw {
                                let mut edges = [FVector { x: 0.0, y: 0.0, z: 0.0 }; 32];
                                let mut edge_count = 0;
                                if !(*(*(*s).data).first_volumetric.cast::<*mut FVolActorLink>()).is_null() {
                                    for i in 0..num {
                                        let previous =
                                            *pts.add(if i == 0 { num as usize - 1 } else { i as usize - 1 });
                                        if (*previous).int_y != -1 {
                                            let v = cross((**pts.add(i as usize)).point, (*previous).point);
                                            edges[edge_count] = hp2_core::math::vector_unsafe_normal(v);
                                            edge_count += 1;
                                        }
                                    }
                                }
                                if merge.is_null() {
                                    (*temporary).i_node = index;
                                    (*temporary).i_zone = (*node(s, index)).i_zone[front] as i32;
                                    (*temporary).zone = zone_actor(s, (*temporary).i_zone)?;
                                    (*temporary).i_surf = (*node(s, index)).i_surf;
                                    (*temporary).poly_flags = flags;
                                    (*temporary).next = (*frame).draw[bin];
                                    (*temporary).surf_next = *all.add((*temporary).i_surf as usize);
                                    *all.add((*temporary).i_surf as usize) = temporary;
                                    (*temporary).volumetrics = null_mut();
                                    let mut link =
                                        *(*(*s).data).first_volumetric.cast::<*mut FVolActorLink>();
                                    while !link.is_null() {
                                        if volume_visible(s, link, &edges[..edge_count])? {
                                            link_volume(s, temporary, (*link).actor)?;
                                        }
                                        link = (*link).next;
                                    }
                                    if (*(*s).data).capabilities & SPAN == 0 {
                                        save_poly(s, temporary, index, pts, num, null_mut())?;
                                        release(s, temp_span)?;
                                    }
                                    a.pointers[0] = (*temporary).zone;
                                    call(s, OcclusionOperation::ObjectIndex, &mut a)?;
                                    (*temporary).key = a.integers[0].wrapping_shl(26);
                                    let texture = (*surf(s, (*node(s, index)).i_surf)).texture;
                                    if !texture.is_null() {
                                        a.pointers[0] = texture;
                                        call(s, OcclusionOperation::TextureInfo, &mut a)?;
                                        (*temporary).key = (*temporary).key.wrapping_add(a.integers[1]);
                                        if !a.pointers[1].is_null() {
                                            a.pointers[0] = a.pointers[1];
                                            call(s, OcclusionOperation::ObjectIndex, &mut a)?;
                                            (*temporary).key =
                                                (*temporary).key.wrapping_add(a.integers[0].wrapping_shl(12));
                                        }
                                    }
                                    (*frame).draw[bin] = temporary;
                                    temporary = alloc_draw(s, false)?;
                                    *(*(*s).data).polys_draw = (*(*(*s).data).polys_draw).wrapping_add(1);
                                } else {
                                    if (*(*s).data).capabilities & SPAN == 0 {
                                        save_poly(s, merge, index, pts, num, (*merge).polys)?;
                                    } else {
                                        merge_span(s, ptr::addr_of_mut!((*merge).span), temp_span, false)?;
                                    }
                                    release(s, temp_span)?;
                                    let mut link =
                                        *(*(*s).data).first_volumetric.cast::<*mut FVolActorLink>();
                                    while !link.is_null() {
                                        let mut other = (*merge).volumetrics;
                                        while !other.is_null() && (*other).actor != (*link).actor {
                                            other = (*other).next;
                                        }
                                        if other.is_null() && volume_visible(s, link, &edges[..edge_count])? {
                                            link_volume(s, merge, (*link).actor)?;
                                        }
                                        link = (*link).next;
                                    }
                                }
                                (*node(s, index)).node_flags &= !8;
                                *(*(*s).data).nodes_draw = (*(*(*s).data).nodes_draw).wrapping_add(1);
                                if (*span).valid_lines <= 0 {
                                    let mut out = 0;
                                    for i in 0..active_count {
                                        active[out] = active[i];
                                        if active[i] != zone {
                                            out += 1;
                                        }
                                    }
                                    active_count = out;
                                    active_mask &= !(1u64 << zone);
                                    if active_count == 0 {
                                        break 'traverse;
                                    }
                                }
                            }
                        }
                        index = (*node(s, index)).i_plane;
                        if index == -1 {
                            break;
                        }
                    }
                    index = original;
                    n = *node(s, index);
                    let front = (plane_dot(n.plane, origin) > 0.0) as usize;
                    leaf_dynamics(s, index, 1 - front, was, zones.as_mut_ptr(), mask, volumetric)?;
                    if (*top).far != -1 {
                        index = (*top).far;
                        was = (*top).far_outside;
                        pass = 0;
                        continue;
                    }
                }
            }
        }
        top = (*top).next;
        if top.is_null() {
            break;
        }
        index = (*top).node;
        was = (*top).outside;
        pass = (*top).pass;
    }
    stat(s, 6, view_zone)?;
    for zone in &zones {
        if zone.end_y != 0 {
            stat(s, 7, 0)?;
        }
    }
    stat(s, 1, 0)
}

/// Runs frame occlusion through the native invoke table; returns 1 on success and 0 when a native leaf failed.
///
/// # Safety
/// `s` must point to a valid `Hp2ScenePipelineState` used by no one else during the call;
/// every pointer in its `data` and its `invoke`/memory callbacks must stay live for this
/// frame and any recursive child-frame work.
pub unsafe fn occlude_frame(s: *mut Hp2ScenePipelineState) -> i32 {
    let ops = NativeOcclusionOps { state: s };
    occlude_frame_with(ptr::addr_of_mut!((*s).data), &ops).is_ok() as i32
}

/// Runs source frame orchestration with the caller's typed provider.
///
/// # Safety
/// Every pointer in `data` stays live for this frame and recursive child work.
pub unsafe fn occlude_frame_with(
    data: *mut Hp2ScenePipelineData,
    ops: &dyn OcclusionOps,
) -> Result<(), RenderError> {
    let mut context = OcclusionContext { data, ops };
    occlude_frame_inner(&mut context)
}

unsafe fn occlude_frame_inner(s: *mut OcclusionContext<'_>) -> Result<(), RenderError> {
    let frame = (*(*s).data).frame.cast::<FSceneNode>();
    let mut a = Hp2ScenePipelineArgs::default();
    a.pointers[0] = (*s).data.cast();
    call(s, OcclusionOperation::Snapshot, &mut a)?;
    call(s, OcclusionOperation::AllocateDynamics, &mut a)?;
    if (*(*(*s).data).surf_lights.cast::<*mut *mut FActorLink>()).is_null()
        || count((*(*s).data).surfs) > *(*(*s).data).max_surf_lights
    {
        *(*(*s).data).max_surf_lights = count((*(*s).data).surfs);
        a.integers[0] = 0;
        call(s, OcclusionOperation::AllocateLights, &mut a)?;
    }
    if count((*(*s).data).leaves) != 0
        && ((*(*(*s).data).leaf_lights.cast::<*mut *mut FVolActorLink>()).is_null()
            || count((*(*s).data).leaves) > *(*(*s).data).max_leaf_lights)
    {
        *(*(*s).data).max_leaf_lights = count((*(*s).data).leaves);
        a.integers[0] = 1;
        call(s, OcclusionOperation::AllocateLights, &mut a)?;
    }
    *(*(*s).data).num_dyn_light_surfs = 0;
    *(*(*s).data).num_dyn_light_leaves = 0;
    a.pointers[0] = if (*(*s).data).behind_view != 0 || !(*frame).parent.is_null() {
        null_mut()
    } else if !(*(*s).data).view_target.is_null() {
        (*(*s).data).view_target
    } else {
        (*(*s).data).actor
    };
    call(s, OcclusionOperation::SetupDynamics, &mut a)?;
    call(s, OcclusionOperation::OccludeBsp, &mut a)?;
    for pass in 0..3 {
        let mut draw = (*frame).draw[pass];
        while !draw.is_null() {
            (*draw).surf_lights =
                *(*(*(*s).data).surf_lights.cast::<*mut *mut FActorLink>()).add((*draw).i_surf as usize);
            draw = (*draw).next;
        }
    }
    if count((*(*s).data).leaves) != 0 {
        let mut sprite = (*frame).sprite;
        while !sprite.is_null() {
            a.pointers[0] = (*sprite).actor;
            call(s, OcclusionOperation::ActorLeaf, &mut a)?;
            if a.integers[0] != -1 {
                (*sprite).leaf_lights = *(*(*(*s).data).leaf_lights.cast::<*mut *mut FVolActorLink>())
                    .add(a.integers[0] as usize);
            }
            sprite = (*sprite).render_next;
        }
    }
    // Cleanup precedes recursion: a child's global dynamic-light cache must not
    // overwrite the parent associations, which have just been copied above.
    ptr::write_bytes(
        array::<FDynamicsCache>((*(*s).data).dynamics),
        0,
        count((*(*s).data).dynamics) as usize,
    );
    for i in 0..*(*(*s).data).num_dyn_light_surfs {
        let index = *(*(*s).data).dyn_light_surfs.cast::<i32>().add(i as usize);
        *(*(*(*s).data).surf_lights.cast::<*mut *mut FActorLink>()).add(index as usize) = null_mut();
    }
    for i in 0..*(*(*s).data).num_dyn_light_leaves {
        let index = *(*(*s).data).dyn_light_leaves.cast::<i32>().add(i as usize);
        *(*(*(*s).data).leaf_lights.cast::<*mut *mut FVolActorLink>()).add(index as usize) = null_mut();
    }
    let mut child = (*frame).child;
    while !child.is_null() {
        a.pointers[0] = child.cast();
        call(s, OcclusionOperation::OccludeFrame, &mut a)?;
        child = (*child).sibling;
    }
    Ok(())
}

pub mod helpers_core;

pub mod hp2_scene_pipeline_helper_geometry;

pub mod helper_frames;

pub mod draw;
