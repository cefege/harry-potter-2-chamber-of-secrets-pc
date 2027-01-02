//! Callback-free Core operations for canonical `ULodMesh` rendering.

use super::super::super::URender;
use hp2_abi::engine::generated::{
    self as generated, AActor, CFSkelHeader, FMeshAnimSeq, FSceneNode, FTextureInfo, MotionChunk, TArrayRaw,
    UAnimation, UCanvas, UClient, ULevel, ULodMesh, USkeletalMesh, UTexture, UViewport, VBoneInfIndex,
    VBoneInfluence,
};
use hp2_abi::render_particle::FTransTexture;
use hp2_abi::render_scene::FDynamicSprite;
use hp2_abi::render_span::FMemMark;
use hp2_abi::{FCoords, FPlane, FVector};
use hp2_core::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use hp2_render::RenderError;
use hp2_render::mesh_lod_pipeline::{
    self, LodAllocation, LodAnimationKind, LodAnimationOwner, LodArrayView, LodDebug, LodDrawOps,
    LodDrawState, LodLightVertex, LodLine, LodLiveState, LodTexture,
};
use hp2_render::mesh_shared::{self, MeshBatchDraw, MeshSharedGeometry, MeshSharedOps, MeshTextureInfo};
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_void},
    fmt::{self, Write as _},
    mem, ptr,
    sync::Mutex,
};

/// `[WgpuDrv.WgpuRenderDevice] HighDetailModels`: draw meshes at full detail
/// instead of reducing vertices with distance (`ShapeLODMode` 0, fix 1.0).
static HIGH_DETAIL_MODELS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static FULL_DETAIL_LOD_MODE: i32 = 0;

#[cfg(feature = "renderer-wgpu")]
pub(crate) fn set_high_detail_models(on: bool) {
    HIGH_DETAIL_MODELS.store(on, std::sync::atomic::Ordering::Relaxed);
}

static SKEL_LINKUP: Mutex<()> = Mutex::new(());
impl CoreSkelHost<'_, '_> {
    fn array<T>(raw: &TArrayRaw) -> &[T] {
        if raw.num <= 0 || raw.data.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(raw.data.cast::<T>(), raw.num as usize) }
        }
    }

    fn set_array<T>(raw: *mut TArrayRaw, values: &mut Vec<T>) {
        unsafe {
            (*raw).data = values.as_mut_ptr().cast();
            (*raw).num = values.len() as i32;
            (*raw).max = values.len() as i32;
        }
    }
}
// FNV-1a over explicitly ordered little-endian float bits, never object addresses.
fn trace_float(hash: &mut u64, value: f32) {
    for byte in value.to_bits().to_le_bytes() {
        *hash = (*hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
}

fn trace_vector(hash: &mut u64, value: FVector) {
    trace_float(hash, value.x);
    trace_float(hash, value.y);
    trace_float(hash, value.z);
}

fn trace_coords(hash: &mut u64, value: &FCoords) {
    trace_vector(hash, value.origin);
    trace_vector(hash, value.x_axis);
    trace_vector(hash, value.y_axis);
    trace_vector(hash, value.z_axis);
}

const TRACE_HASH_INIT: u64 = 0xcbf29ce484222325;

impl crate::skeletal::SkelHost for CoreSkelHost<'_, '_> {
    fn trace_bases_enabled(&self) -> bool {
        crate::render_owner::lighting::ron_trace_active().is_some()
    }

    fn trace_bases(&self, bases: &[FCoords]) {
        let mut hash = TRACE_HASH_INIT;
        for base in bases {
            trace_coords(&mut hash, base);
        }
        if let Some(trace) = crate::render_owner::lighting::ron_trace_active() {
            eprintln!(
                "ron_render stage=skeletal_bases trace={trace:?} count={} fnv1a64={hash:016x}",
                bases.len()
            );
        }
    }

    fn sin_tab(&self, index: i32) -> f32 {
        hp2_core::math::sin_tab_inline(index, hp2_core::math::trig_table())
    }

    fn cos_tab(&self, index: i32) -> f32 {
        hp2_core::math::cos_tab_inline(index, hp2_core::math::trig_table())
    }

    fn cache_get(
        &self,
        owner: *const AActor,
        item: &mut *mut c_void,
    ) -> crate::skeletal::SkelResult<*mut u8> {
        let mut cache = self
            .engine
            .cache
            .try_borrow_mut()
            .map_err(|_| self.record(RuntimeError::new("Skeletal cache is already borrowed")))?;
        let Some(cache) = cache.as_mut() else {
            return Err(self.record(RuntimeError::new("Skeletal cache is unavailable")));
        };
        match unsafe { cache.get(self.access, Self::cache_id(owner), 16) } {
            Some((data, cache_item)) => {
                *item = cache_item.cast();
                Ok(data)
            }
            None => {
                *item = ptr::null_mut();
                Ok(ptr::null_mut())
            }
        }
    }

    fn cache_create(
        &self,
        owner: *const AActor,
        bytes: usize,
        item: &mut *mut c_void,
    ) -> crate::skeletal::SkelResult<*mut u8> {
        let Ok(size) = i32::try_from(bytes) else {
            return Err(self.record(RuntimeError::new("Skeletal cache allocation exceeds engine limits")));
        };
        let mut cache = self
            .engine
            .cache
            .try_borrow_mut()
            .map_err(|_| self.record(RuntimeError::new("Skeletal cache is already borrowed")))?;
        let Some(cache) = cache.as_mut() else {
            return Err(self.record(RuntimeError::new("Skeletal cache is unavailable")));
        };
        match unsafe { cache.create(self.access, Self::cache_id(owner), size, 16, 0) } {
            Ok((data, cache_item)) => {
                *item = cache_item.cast();
                Ok(data)
            }
            Err(error) => Err(self.record(error)),
        }
    }

    fn cache_flush(&self, owner: *const AActor) -> crate::skeletal::SkelResult<()> {
        let mut cache = self
            .engine
            .cache
            .try_borrow_mut()
            .map_err(|_| self.record(RuntimeError::new("Skeletal cache is already borrowed")))?;
        let Some(cache) = cache.as_mut() else {
            return Err(self.record(RuntimeError::new("Skeletal cache is unavailable")));
        };
        cache.flush(self.access, Self::cache_id(owner), u32::MAX, 0).map_err(|error| self.record(error))
    }

    fn cache_unlock(&self, item: *mut c_void) -> crate::skeletal::SkelResult<()> {
        if item.is_null() {
            return Ok(());
        }
        let mut cache = self
            .engine
            .cache
            .try_borrow_mut()
            .map_err(|_| self.record(RuntimeError::new("Skeletal cache is already borrowed")))?;
        let Some(cache) = cache.as_mut() else {
            return Err(self.record(RuntimeError::new("Skeletal cache is unavailable")));
        };
        unsafe { cache.unlock(self.access, item.cast()) }.map_err(|error| self.record(error))
    }

    fn warn_missing_link(&self, mesh: *const USkeletalMesh, bone: usize) -> crate::skeletal::SkelResult<()> {
        let result = (|| {
            let mesh = unsafe { &*mesh };
            let bones = Self::array::<generated::FMeshBone>(&mesh.ref_skeleton);
            let name = bones
                .get(bone)
                .map(|entry| self.access.name_text(i32::from_ne_bytes(entry.name)))
                .transpose()?;
            let category = self.access.intern_str("Warning", hp2_core::name_owner::FindName::Add)?;
            let mut message =
                "Warning: missing bone/animation link".chars().map(u32::from).collect::<Vec<_>>();
            if let Some(name) = name {
                message.extend(" for ".chars().map(u32::from));
                message.extend(name.into_iter().take_while(|unit| *unit != 0));
            }
            self.access.emit_log(category, &message)
        })();
        result.map_err(|error| self.record(error))
    }

    fn remove_aux(
        &self,
        owner: *mut AActor,
        index: usize,
        channel: *mut AActor,
    ) -> crate::skeletal::SkelResult<()> {
        let result = (|| {
            let level = unsafe { (*owner).x_level.cast::<ULevel>() };
            unsafe {
                crate::level_lifecycle_owner::destroy_actor(self.access, level, channel, false)?;
            }
            let array = unsafe { ptr::addr_of_mut!((*owner).aux_anims) };
            let num = unsafe { (*array).num };
            if index >= num.max(0) as usize {
                return Err(RuntimeError::new("Skeletal auxiliary animation index is out of range"));
            }
            unsafe {
                let data = (*array).data.cast::<*mut AActor>();
                ptr::copy(data.add(index + 1), data.add(index), num as usize - index - 1);
                (*array).num -= 1;
            }
            Ok(())
        })();
        result.map_err(|error| self.record(error))
    }

    fn debug_pivots(
        &self,
        mesh: *mut USkeletalMesh,
        bases: *const FCoords,
        num: usize,
    ) -> crate::skeletal::SkelResult<()> {
        self.remember_debug_arrays(mesh);
        let result = (|| {
            let ref_skeleton = unsafe { ptr::read(ptr::addr_of!((*mesh).ref_skeleton)) };
            let bones = Self::array::<generated::FMeshBone>(&ref_skeleton);
            if num > bones.len() {
                return Err(RuntimeError::new("Skeletal pivot count exceeds reference skeleton"));
            }
            let mut pivots = self.debug_pivots.borrow_mut();
            let mut parents = self.debug_parents.borrow_mut();
            pivots.clear();
            parents.clear();
            pivots.reserve(num);
            parents.reserve(num);
            for (i, bone) in bones[..num].iter().enumerate() {
                pivots.push(unsafe { (*bases.add(i)).origin });
                parents.push(bone.parent_index);
            }
            Self::set_array(unsafe { ptr::addr_of_mut!((*mesh).debug_pivots) }, &mut pivots);
            Self::set_array(unsafe { ptr::addr_of_mut!((*mesh).debug_parents) }, &mut parents);
            Ok(())
        })();
        result.map_err(|error| self.record(error))
    }

    fn debug_influences(&self, mesh: *mut USkeletalMesh) -> crate::skeletal::SkelResult<()> {
        self.remember_debug_arrays(mesh);
        let result = (|| {
            let frame_verts = unsafe { (*mesh).frame_verts };
            let bone_weight_idx = unsafe { ptr::read(ptr::addr_of!((*mesh).bone_weight_idx)) };
            let bone_weights = unsafe { ptr::read(ptr::addr_of!((*mesh).bone_weights)) };
            let count = usize::try_from(frame_verts.max(0))
                .map_err(|_| RuntimeError::new("Invalid skeletal frame vertex count"))?;
            let indices = Self::array::<VBoneInfIndex>(&bone_weight_idx);
            let weights = Self::array::<VBoneInfluence>(&bone_weights);
            let mut influences = self.debug_influences.borrow_mut();
            influences.clear();
            influences.resize(count, 0);
            for index in indices {
                let start = usize::from(index.weight_index);
                let end = start.saturating_add(usize::from(index.number)).min(weights.len());
                for weight in weights.get(start..end).unwrap_or_default() {
                    let point = usize::from(weight.point_index);
                    if weight.bone_weight != 0
                        && let Some(total) = influences.get_mut(point)
                    {
                        *total = total.saturating_add(1);
                    }
                }
            }
            Self::set_array(unsafe { ptr::addr_of_mut!((*mesh).debug_verts) }, &mut influences);
            Ok(())
        })();
        result.map_err(|error| self.record(error))
    }

    fn fail_check(&self, expr: &CStr) -> crate::skeletal::SkelResult<()> {
        Err(self.record(RuntimeError::new(&format!(
            "Skeletal mesh assertion failed: {}",
            expr.to_string_lossy()
        ))))
    }

    fn animation_sequence(
        &self,
        anim: *mut UAnimation,
        name: [u8; 4],
    ) -> crate::skeletal::SkelResult<*const FMeshAnimSeq> {
        if anim.is_null() {
            return Ok(ptr::null());
        }
        let sequences = Self::array::<FMeshAnimSeq>(unsafe { &(*anim).anim_seqs });
        Ok(sequences
            .iter()
            .find(|sequence| sequence.name == name)
            .map_or(ptr::null(), |sequence| sequence as *const FMeshAnimSeq))
    }

    fn animation_movement(
        &self,
        anim: *mut UAnimation,
        name: [u8; 4],
    ) -> crate::skeletal::SkelResult<*const MotionChunk> {
        if anim.is_null() {
            return Ok(ptr::null());
        }
        let animation = unsafe { &*anim };
        let sequences = Self::array::<FMeshAnimSeq>(&animation.anim_seqs);
        let Some(index) = sequences.iter().position(|sequence| sequence.name == name) else {
            return Ok(ptr::null());
        };
        let movements = Self::array::<MotionChunk>(&animation.moves);
        Ok(movements.get(index).map_or(ptr::null(), ptr::from_ref))
    }

    fn with_cache<R>(
        &self,
        owner: *const AActor,
        body: impl FnOnce(*mut CFSkelHeader) -> crate::skeletal::SkelResult<R>,
    ) -> crate::skeletal::SkelResult<R> {
        let mut item = ptr::null_mut();
        let cache = self.cache_get(owner, &mut item)?;
        let result = body(cache.cast());
        let unlock = self.cache_unlock(item);
        match result {
            Err(error) => {
                let _ = unlock;
                Err(error)
            }
            Ok(value) => {
                unlock?;
                Ok(value)
            }
        }
    }

    fn with_linkup<R>(
        &self,
        body: impl FnOnce() -> crate::skeletal::SkelResult<R>,
    ) -> crate::skeletal::SkelResult<R> {
        let _guard = SKEL_LINKUP
            .lock()
            .map_err(|_| self.record(RuntimeError::new("Skeletal link-up lock is poisoned")))?;
        body()
    }

    fn with_bases<R>(
        &self,
        num: usize,
        body: impl FnOnce(*mut FCoords) -> crate::skeletal::SkelResult<R>,
    ) -> crate::skeletal::SkelResult<R> {
        unsafe { self.with_temp(num, mem::size_of::<FCoords>(), false, |ptr| body(ptr.cast())) }
    }

    fn with_vertices<R>(
        &self,
        num: usize,
        body: impl FnOnce(*mut FVector) -> crate::skeletal::SkelResult<R>,
    ) -> crate::skeletal::SkelResult<R> {
        unsafe { self.with_temp(num, mem::size_of::<FVector>(), true, |ptr| body(ptr.cast())) }
    }
}
/// Builds the one-shot skeletal host used by particle mesh queries.
fn particle_skel_host<'a, 'b>(
    access: CoreAccess<'a>,
    engine: &'a crate::core_owner::EngineState,
    error: &'b RefCell<Option<RuntimeError>>,
    debug_pivots: &'b RefCell<Vec<FVector>>,
    debug_parents: &'b RefCell<Vec<i32>>,
    debug_influences: &'b RefCell<Vec<u8>>,
    debug_original: &'b RefCell<Option<[TArrayRaw; 3]>>,
) -> CoreSkelHost<'a, 'b> {
    CoreSkelHost { access, engine, error, debug_pivots, debug_parents, debug_influences, debug_original }
}

/// `USkeletalMesh::GetRenderBoundingBox(Owner, 0)` for the canonical particle system.
pub(super) unsafe fn skeletal_bounds(
    access: CoreAccess<'_>,
    mesh: *mut USkeletalMesh,
    actor: *mut AActor,
) -> RuntimeResult<FCoords> {
    let engine = access
        .owner_context::<crate::core_owner::EngineState>()
        .ok_or_else(|| RuntimeError::new("Particle skeletal bounds have no Engine owner"))?;
    let error = RefCell::new(None);
    let pivots = RefCell::new(Vec::new());
    let parents = RefCell::new(Vec::new());
    let influences = RefCell::new(Vec::new());
    let original = RefCell::new(None);
    let host = particle_skel_host(access, engine, &error, &pivots, &parents, &influences, &original);
    let result = unsafe { crate::skeletal::get_render_bounding_box(&host, mesh, actor) };
    match (result, error.into_inner()) {
        (Ok(coords), None) => Ok(coords),
        (_, Some(error)) => Err(error),
        (Err(error), None) => {
            Err(RuntimeError::new(&format!("USkeletalMesh::GetRenderBoundingBox failed ({})", error.0,)))
        }
    }
}

/// Runs a canonical skeletal-mesh query with the particle-style Core cache host.
fn with_particle_skel_host<R>(
    access: CoreAccess<'_>,
    label: &'static str,
    body: impl FnOnce(&CoreSkelHost<'_, '_>) -> crate::skeletal::SkelResult<R>,
) -> RuntimeResult<R> {
    let engine =
        access.owner_context::<crate::core_owner::EngineState>().ok_or_else(|| RuntimeError::new(label))?;
    let error = RefCell::new(None);
    let pivots = RefCell::new(Vec::new());
    let parents = RefCell::new(Vec::new());
    let influences = RefCell::new(Vec::new());
    let original = RefCell::new(None);
    let host = particle_skel_host(access, engine, &error, &pivots, &parents, &influences, &original);
    let result = body(&host);
    match (result, error.into_inner()) {
        (Ok(value), None) => Ok(value),
        (_, Some(error)) => Err(error),
        (Err(error), None) => Err(RuntimeError::new(&format!("{label} failed ({})", error.0))),
    }
}

/// `USkeletalMesh::GetRootMovement(Owner)` for canonical actor ticking.
pub(crate) unsafe fn skeletal_root_movement(
    access: CoreAccess<'_>,
    mesh: *mut USkeletalMesh,
    owner: *mut AActor,
) -> RuntimeResult<FVector> {
    with_particle_skel_host(access, "USkeletalMesh::GetRootMovement failed", |host| unsafe {
        crate::skeletal::get_root_movement(host, mesh, owner)
    })
}

/// `USkeletalMesh::AdjustRootMovement(Owner, Adjust)` for canonical actor ticking.
pub(crate) unsafe fn skeletal_adjust_root_movement(
    access: CoreAccess<'_>,
    _mesh: *mut USkeletalMesh,
    owner: *mut AActor,
    adjust: FVector,
) -> RuntimeResult<()> {
    with_particle_skel_host(access, "USkeletalMesh::AdjustRootMovement failed", |host| unsafe {
        crate::skeletal::adjust_root_movement(host, owner, adjust)
    })
}

/// `USkeletalMesh::GetBoneCoords(Owner, Bone)` for canonical physics.
pub(crate) unsafe fn skeletal_bone_coords(
    access: CoreAccess<'_>,
    mesh: *mut USkeletalMesh,
    owner: *mut AActor,
    bone: i32,
) -> RuntimeResult<FCoords> {
    with_particle_skel_host(access, "USkeletalMesh::GetBoneCoords failed", |host| unsafe {
        crate::skeletal::get_bone_coords(host, mesh, owner, bone)
    })
}

/// `USkeletalMesh::GetFrame` into a `FVector` array for the canonical particle system.
pub(super) unsafe fn skeletal_frame(
    access: CoreAccess<'_>,
    mesh: *mut USkeletalMesh,
    actor: *mut AActor,
    coords: FCoords,
    points: &mut [FVector],
) -> RuntimeResult<()> {
    let engine = access
        .owner_context::<crate::core_owner::EngineState>()
        .ok_or_else(|| RuntimeError::new("Particle skeletal frame has no Engine owner"))?;
    let error = RefCell::new(None);
    let pivots = RefCell::new(Vec::new());
    let parents = RefCell::new(Vec::new());
    let influences = RefCell::new(Vec::new());
    let original = RefCell::new(None);
    let host = particle_skel_host(access, engine, &error, &pivots, &parents, &influences, &original);
    let mut requested = points.len() as i32;
    let result = unsafe {
        crate::skeletal::get_frame(
            &host,
            mesh,
            points.as_mut_ptr().cast::<u8>(),
            mem::size_of::<FVector>() as i32,
            coords,
            actor,
            &mut requested,
        )
    };
    match (result, error.into_inner()) {
        (Ok(()), None) => Ok(()),
        (_, Some(error)) => Err(error),
        (Err(error), None) => {
            Err(RuntimeError::new(&format!("USkeletalMesh::GetFrame failed ({})", error.0,)))
        }
    }
}

struct CoreSkelHost<'a, 'b> {
    access: CoreAccess<'a>,
    engine: &'a crate::core_owner::EngineState,
    error: &'b RefCell<Option<RuntimeError>>,
    debug_pivots: &'b RefCell<Vec<FVector>>,
    debug_parents: &'b RefCell<Vec<i32>>,
    debug_influences: &'b RefCell<Vec<u8>>,
    debug_original: &'b RefCell<Option<[TArrayRaw; 3]>>,
}

impl CoreSkelHost<'_, '_> {
    fn record(&self, error: RuntimeError) -> crate::skeletal::SkelError {
        let mut slot = self.error.borrow_mut();
        if slot.is_none() {
            *slot = Some(error);
        }
        crate::skeletal::SkelError(1)
    }

    fn cache_id(owner: *const AActor) -> u64 {
        unsafe { hp2_core::cache_id::object(0x34, (*owner).index as u32, 0) }
    }

    unsafe fn with_temp<R>(
        &self,
        num: usize,
        stride: usize,
        clear: bool,
        body: impl FnOnce(*mut u8) -> crate::skeletal::SkelResult<R>,
    ) -> crate::skeletal::SkelResult<R> {
        let Some(bytes) = num.checked_mul(stride) else {
            return Err(self.record(RuntimeError::new("Skeletal temporary array size overflow")));
        };
        let Ok(size) = i32::try_from(bytes) else {
            return Err(self.record(RuntimeError::new("Skeletal temporary array exceeds engine limits")));
        };
        let mark = unsafe { self.engine.memory.mark() };
        struct Pop<'a> {
            memory: &'a hp2_core::mem_owner::MemStackOwner,
            mark: FMemMark,
        }
        impl Drop for Pop<'_> {
            fn drop(&mut self) {
                unsafe {
                    self.memory.pop(&self.mark);
                }
            }
        }
        let _pop = Pop { memory: &self.engine.memory, mark };
        let ptr = match unsafe { self.engine.memory.push_bytes(size, 16) } {
            Ok(ptr) => ptr.cast::<u8>(),
            Err(error) => return Err(self.record(error)),
        };
        if clear && !ptr.is_null() {
            unsafe {
                ptr::write_bytes(ptr, 0, bytes);
            }
        }
        body(ptr)
    }

    fn remember_debug_arrays(&self, mesh: *mut USkeletalMesh) {
        let mut originals = self.debug_original.borrow_mut();
        if originals.is_none() {
            unsafe {
                *originals = Some([
                    ptr::read(ptr::addr_of!((*mesh).debug_pivots)),
                    ptr::read(ptr::addr_of!((*mesh).debug_parents)),
                    ptr::read(ptr::addr_of!((*mesh).debug_verts)),
                ]);
            }
        }
    }
}

struct CoreLodDrawOps<'a> {
    access: CoreAccess<'a>,
    render: *mut URender,
    frame: *mut FSceneNode,
    sprite: *mut FDynamicSprite,
    actor: *mut AActor,
    mesh: *mut ULodMesh,
    viewport: *mut UViewport,
    device: *mut generated::URenderDevice,
    client: *mut UClient,
    state: *mut LodDrawState,
    error: RefCell<Option<RuntimeError>>,
    light_setup: RefCell<Option<crate::render_owner::lighting::ActorSetup<'a>>>,
    trace: Option<crate::render_owner::lighting::RonTrace>,
    trace_vertex: u32,
    texture_started: RefCell<Option<u32>>,
    mesh_started: RefCell<Option<u32>>,
    draw_started: RefCell<Option<u32>>,
    frame_started: RefCell<Option<u32>>,
    light_started: RefCell<Option<u32>>,
    light_setup_started: RefCell<Option<u32>>,
    animation_owner: Cell<*mut AActor>,
    environment: *mut UTexture,
    locked_textures: u16,
    debug_pivots: RefCell<Vec<FVector>>,
    debug_parents: RefCell<Vec<i32>>,
    debug_influences: RefCell<Vec<u8>>,
    debug_original: RefCell<Option<[TArrayRaw; 3]>>,
}
impl Drop for CoreLodDrawOps<'_> {
    fn drop(&mut self) {
        if let Some([pivots, parents, influences]) = self.debug_original.get_mut().take() {
            unsafe {
                ptr::write(ptr::addr_of_mut!((*self.mesh.cast::<USkeletalMesh>()).debug_pivots), pivots);
                ptr::write(ptr::addr_of_mut!((*self.mesh.cast::<USkeletalMesh>()).debug_parents), parents);
                ptr::write(ptr::addr_of_mut!((*self.mesh.cast::<USkeletalMesh>()).debug_verts), influences);
            }
        }
    }
}

impl CoreLodDrawOps<'_> {
    fn record(&self, error: RuntimeError) {
        let mut slot = self.error.borrow_mut();
        if slot.is_none() {
            *slot = Some(error);
        }
    }

    fn result<T>(&self, result: RuntimeResult<T>) -> Result<T, RenderError> {
        result.map_err(|error| {
            self.record(error);
            RenderError
        })
    }

    fn fail<T>(&self, message: &'static str) -> Result<T, RenderError> {
        self.record(RuntimeError::new(message));
        Err(RenderError)
    }

    fn stat_add(&self, field: unsafe fn(*mut generated::FStats) -> *mut i32, amount: i32) {
        if generated::ENGINE_BUILD_STATS == 0 {
            return;
        }
        let Some(engine) = self.access.owner_context::<crate::core_owner::EngineState>() else {
            return;
        };
        let stats = engine.render_graph.stats_ptr();
        if !stats.is_null() {
            // SAFETY: the active Engine owns its mutable statistics record on the render thread.
            unsafe {
                let slot = field(stats);
                slot.write_unaligned(slot.read_unaligned().wrapping_add(amount));
            }
        }
    }

    fn stat_start(&self, field: unsafe fn(*mut generated::FStats) -> *mut i32) -> Option<u32> {
        if generated::ENGINE_BUILD_STATS == 0 {
            return None;
        }
        let engine = self.access.owner_context::<crate::core_owner::EngineState>()?;
        let stats = engine.render_graph.stats_ptr();
        if stats.is_null() {
            return None;
        }
        let slot = unsafe { field(stats) };
        let now = hp2_core::unix_clock::cycles();
        unsafe {
            slot.write_unaligned(slot.read_unaligned().wrapping_sub(now as i32));
        }
        Some(now)
    }

    fn stat_finish(
        &self,
        field: unsafe fn(*mut generated::FStats) -> *mut i32,
        start: &RefCell<Option<u32>>,
    ) {
        if let Some(began) = start.borrow_mut().take() {
            let elapsed = hp2_core::unix_clock::cycles().wrapping_sub(began).wrapping_sub(34) as i32;
            if let Some(engine) = self.access.owner_context::<crate::core_owner::EngineState>() {
                let stats = engine.render_graph.stats_ptr();
                if !stats.is_null() {
                    unsafe {
                        let slot = field(stats);
                        slot.write_unaligned(slot.read_unaligned().wrapping_add(elapsed));
                    }
                }
            }
        }
    }

    fn take_error(&self) -> Option<RuntimeError> {
        self.error.borrow_mut().take()
    }

    fn array<T>(
        &self,
        raw: *const generated::TArrayRaw,
        label: &'static str,
    ) -> RuntimeResult<(*mut T, usize)> {
        if raw.is_null() {
            return Err(RuntimeError::new(label));
        }
        // SAFETY: each pointer addresses a live TArray header in the draw mesh.
        let raw = unsafe { &*raw };
        if raw.num < 0 || raw.max < raw.num || (raw.num != 0 && raw.data.is_null()) {
            return Err(RuntimeError::new(label));
        }
        Ok((raw.data.cast(), raw.num as usize))
    }

    fn texture_info_ptr(index: usize) -> *mut FTextureInfo {
        unsafe { ptr::addr_of_mut!((*mesh_shared::storage()).texture_info).cast::<FTextureInfo>().add(index) }
    }

    fn environment_info_ptr() -> *mut FTextureInfo {
        unsafe { ptr::addr_of_mut!((*mesh_shared::storage()).environment_info).cast() }
    }

    fn stat_result<T>(&self, result: RuntimeResult<T>) -> Result<T, RenderError> {
        self.result(result)
    }

    unsafe fn mesh_view(&self) -> RuntimeResult<(crate::mesh::MeshView<'_>, crate::mesh::OwnerView)> {
        unsafe { super::lod_views(self.mesh, self.actor) }
    }

    fn mesh_texture_ptr(&self, index: i32) -> Result<*mut UTexture, RenderError> {
        let state = unsafe { &*self.state };
        let live = unsafe { &*state.live };
        if index < 0 || index >= live.texture_count {
            return self.fail("LOD mesh texture index is out of range");
        }
        // Matches UMesh::GetTexture's per-actor multi-skin precedence for indexed materials.
        unsafe {
            let multi = ptr::addr_of!((*self.actor).multi_skins)
                .cast::<*mut c_void>()
                .add(index as usize)
                .read_unaligned();
            if !multi.is_null() {
                return Ok(multi.cast());
            }
            let texture =
                (*self.mesh).base.textures.data.cast::<*mut c_void>().add(index as usize).read_unaligned();
            if index != 0 && !texture.is_null() {
                return Ok(texture.cast());
            }
            if !(*self.actor).skin.is_null() {
                return Ok((*self.actor).skin.cast());
            }
            Ok(texture.cast())
        }
    }

    fn finish_lighting(&mut self) -> Result<(), RenderError> {
        if let Some(setup) = self.light_setup.borrow_mut().take() {
            self.stat_result(crate::render_owner::lighting::finish_actor(self.access, setup))?;
        }
        Ok(())
    }
}

fn stat_mesh() -> unsafe fn(*mut generated::FStats) -> *mut i32 {
    |s| unsafe { ptr::addr_of_mut!((*s).mesh_time) }
}
fn stat_get_frame() -> unsafe fn(*mut generated::FStats) -> *mut i32 {
    |s| unsafe { ptr::addr_of_mut!((*s).mesh_get_frame_time) }
}
fn stat_light_setup() -> unsafe fn(*mut generated::FStats) -> *mut i32 {
    |s| unsafe { ptr::addr_of_mut!((*s).mesh_light_setup_time) }
}
fn stat_light() -> unsafe fn(*mut generated::FStats) -> *mut i32 {
    |s| unsafe { ptr::addr_of_mut!((*s).mesh_light_time) }
}
fn stat_tmap() -> unsafe fn(*mut generated::FStats) -> *mut i32 {
    |s| unsafe { ptr::addr_of_mut!((*s).mesh_tmap_time) }
}

impl MeshSharedOps for CoreLodDrawOps<'_> {
    type Error = RenderError;

    unsafe fn allocate_bytes(
        &mut self,
        memory: *mut c_void,
        bytes: usize,
        alignment: i32,
        slow_checks: bool,
        memory_error: *mut i32,
    ) -> Result<*mut c_void, RenderError> {
        if memory.is_null() {
            return self.fail("LOD mesh has no canonical memory stack");
        }
        let size = i32::try_from(bytes).map_err(|_| {
            self.record(RuntimeError::new("LOD mesh allocation exceeds engine limits"));
            RenderError
        })?;
        let _ = (memory, slow_checks);
        let engine = self.access.owner_context::<crate::core_owner::EngineState>().ok_or_else(|| {
            self.record(RuntimeError::new("LOD mesh allocation has no Engine owner"));
            RenderError
        })?;
        match unsafe { engine.memory.push_bytes(size, alignment) } {
            Ok(ptr) => Ok(ptr.cast()),
            Err(error) => {
                if !memory_error.is_null() {
                    unsafe {
                        *memory_error = 1;
                    }
                }
                self.record(error);
                Err(RenderError)
            }
        }
    }

    fn batch_capacity(&mut self) -> Result<usize, RenderError> {
        self.stat_result(unsafe { crate::render_device_owner::max_vertices(self.access, self.device) })
            .map(|n| n.max(0) as usize)
    }

    fn draw_triangles(&mut self, batch: &mut MeshBatchDraw) -> Result<(), RenderError> {
        self.stat_result(unsafe {
            crate::render_device_owner::draw_triangles(
                self.access,
                self.device,
                batch.frame.cast(),
                batch.texture.cast(),
                batch.vertices.cast::<*mut generated::FTransTexture>().cast(),
                batch.vertex_count,
                batch.indices,
                batch.index_count,
                batch.flags,
                batch.span,
            )
        })
    }

    fn subsurface_begin(&mut self) -> Result<(), RenderError> {
        Ok(())
    }
    fn surface_ready(&mut self) -> Result<(), RenderError> {
        Ok(())
    }
    fn surface_timer_begin(&mut self) -> Result<(), RenderError> {
        self.texture_started.replace(self.stat_start(stat_tmap()));
        Ok(())
    }
    fn surface_timer_end(&mut self) -> Result<(), RenderError> {
        self.stat_finish(stat_tmap(), &self.texture_started);
        Ok(())
    }
    fn check_allocation_size(&mut self, bytes: &mut usize) -> Result<(), RenderError> {
        if *bytes > i32::MAX as usize {
            self.fail("LOD mesh allocation exceeds engine limits")
        } else {
            Ok(())
        }
    }
}

impl LodDrawOps for CoreLodDrawOps<'_> {
    fn record_vertex_subset(&mut self, count: i32) -> Result<(), RenderError> {
        let started = self.stat_start(stat_mesh());
        self.mesh_started.replace(started);
        self.draw_started.replace(started);
        self.stat_add(|s| unsafe { ptr::addr_of_mut!((*s).mesh_vert_count) }, unsafe {
            (*self.mesh).model_verts
        });
        self.stat_add(|s| unsafe { ptr::addr_of_mut!((*s).mesh_sub_count) }, count);
        Ok(())
    }

    fn enable_skeletal_debug(&mut self) -> Result<(), RenderError> {
        if self.state.is_null() {
            return self.fail("LOD draw has no live state");
        }
        unsafe {
            let skeletal = self.mesh.cast::<USkeletalMesh>();
            (*skeletal).display_bones = (*self.render).bone_show as i32;
            (*skeletal).display_influences = (*self.render).blend_show as i32;
        }
        Ok(())
    }

    fn allocate_vertices(&mut self, count: i32) -> Result<*mut FTransTexture, RenderError> {
        if count < 0 {
            return self.fail("LOD mesh vertex count is negative");
        }
        let bytes = (count as usize).checked_mul(mem::size_of::<FTransTexture>()).ok_or_else(|| {
            self.record(RuntimeError::new("LOD mesh vertex allocation overflow"));
            RenderError
        })?;
        if bytes > i32::MAX as usize {
            return self.fail("LOD mesh vertex allocation exceeds engine limits");
        }
        let engine = self.access.owner_context::<crate::core_owner::EngineState>().ok_or_else(|| {
            self.record(RuntimeError::new("LOD mesh has no Engine owner"));
            RenderError
        })?;
        // SAFETY: the enclosing draw mark outlives all vertices allocated here.
        let ptr = unsafe { engine.memory.push_bytes(bytes as i32, 16) }.map_err(|e| {
            self.record(e);
            RenderError
        })?;
        if !ptr.is_null() {
            unsafe {
                ptr::write_bytes(ptr.cast::<FTransTexture>(), 0, count as usize);
            }
        }
        Ok(ptr.cast())
    }

    fn transform_vertices(
        &mut self,
        allocation: &mut LodAllocation,
        coordinate_mode: mesh_lod_pipeline::LodCoordinateMode,
    ) -> Result<(), RenderError> {
        *self.frame_started.borrow_mut() = self.stat_start(stat_get_frame());
        if allocation.count < 0 || allocation.data.is_null() && allocation.count != 0 {
            return self.fail("Invalid LOD mesh vertex allocation");
        }
        let coords = if coordinate_mode == mesh_lod_pipeline::LodCoordinateMode::Unit {
            hp2_core::math::unit_coords()
        } else {
            unsafe { *self.state.as_ref().ok_or(RenderError)?.coords }
        };
        if unsafe { self.state.as_ref().is_some_and(|state| state.skeletal != 0) } {
            let engine = self.access.owner_context::<crate::core_owner::EngineState>().ok_or_else(|| {
                self.record(RuntimeError::new("Skeletal mesh draw has no Engine owner"));
                RenderError
            })?;
            let host = CoreSkelHost {
                access: self.access,
                engine,
                error: &self.error,
                debug_pivots: &self.debug_pivots,
                debug_parents: &self.debug_parents,
                debug_influences: &self.debug_influences,
                debug_original: &self.debug_original,
            };
            let mut requested = allocation.count;
            if let Some(trace) = self.trace {
                let mut hash = TRACE_HASH_INIT;
                trace_coords(&mut hash, &coords);
                // SAFETY: the draw owns a live actor.
                let actor = unsafe { &*self.actor };
                eprintln!(
                    "ron_render stage=skeletal_pre trace={trace:?} requested={requested} coords_fnv1a64={hash:016x} anim_sequence={:02x?} anim_frame_bits={:08x} tween_alpha_bits={:08x}",
                    actor.anim_sequence,
                    actor.anim_frame.to_bits(),
                    actor.tween_alpha.to_bits()
                );
            }
            let mut get_frame = || unsafe {
                crate::skeletal::get_frame(
                    &host,
                    self.mesh.cast::<USkeletalMesh>(),
                    allocation.data.cast(),
                    mem::size_of::<FTransTexture>() as i32,
                    coords,
                    self.actor,
                    &mut requested,
                )
            };
            let result = if let Some(trace) = self.trace {
                crate::render_owner::lighting::with_ron_trace(trace, get_frame)
            } else {
                get_frame()
            };
            allocation.count = requested;
            if let Err(error) = result {
                if self.error.borrow().is_none() {
                    self.record(RuntimeError::new(&format!("USkeletalMesh::GetFrame failed ({})", error.0)));
                }
                self.stat_finish(stat_get_frame(), &self.frame_started);
                return Err(RenderError);
            }
            if let Some(trace) = self.trace {
                let mut hash = TRACE_HASH_INIT;
                for index in 0..requested.max(0) as usize {
                    // SAFETY: GetFrame wrote the vertices in this draw allocation.
                    trace_vector(&mut hash, unsafe { (*allocation.data.add(index)).transform.point });
                }
                eprintln!(
                    "ron_render stage=skeletal_post trace={trace:?} vertices={requested} point_fnv1a64={hash:016x}"
                );
            }
            self.stat_finish(stat_get_frame(), &self.frame_started);
            return Ok(());
        }
        let (mesh_view, owner) = match unsafe { self.mesh_view() } {
            Ok(view) => view,
            Err(error) => {
                return {
                    self.record(error);
                    Err(RenderError)
                };
            }
        };
        let lod = crate::lodmesh::LodView {
            base: mesh_view,
            special_verts: unsafe { (*self.mesh).special_verts },
            lod_request: allocation.count,
        };
        let trig_table = hp2_core::math::trig_table();
        let sin = |angle| hp2_core::math::sin_tab_inline(angle, trig_table);
        let cos = |angle| hp2_core::math::cos_tab_inline(angle, trig_table);
        let trig = crate::coords::Trig { sin: &sin, cos: &cos };
        let engine = self.access.owner_context::<crate::core_owner::EngineState>().ok_or_else(|| {
            self.record(RuntimeError::new("LOD mesh has no Engine owner"));
            RenderError
        })?;
        let mut cache = engine.cache.try_borrow_mut().map_err(|_| {
            self.record(RuntimeError::new("Canonical LOD mesh cache is already borrowed"));
            RenderError
        })?;
        let Some(cache) = cache.as_mut() else {
            return self.fail("Canonical LOD mesh cache is unavailable");
        };
        let mut frame_cache = CoreFrameCache { access: self.access, cache, error: None, fallback: None };
        let key = crate::mesh::CacheKey {
            id: hp2_core::cache_id::object(0x30, unsafe { (*self.actor).index as u32 }, 0),
            mesh: self.mesh as usize as u64,
        };
        let result = crate::lodmesh::get_frame(
            &lod,
            &owner,
            coords,
            &trig,
            &mut frame_cache,
            key,
            &mut |index, point| unsafe {
                if index < allocation.count as usize {
                    (*allocation.data.add(index)).transform.point = point;
                }
            },
        );
        allocation.count = result;
        if let Some(error) = frame_cache.error.take() {
            return {
                self.record(error);
                Err(RenderError)
            };
        }
        self.stat_finish(stat_get_frame(), &self.frame_started);
        Ok(())
    }

    fn skeletal_debug(&mut self, debug: &mut LodDebug) -> Result<(), RenderError> {
        unsafe {
            let skel = self.mesh.cast::<USkeletalMesh>();
            debug.pivots = (*skel).debug_pivots.data.cast();
            debug.parents = (*skel).debug_parents.data.cast();
            debug.pivot_count = (*skel).debug_pivots.num;
            debug.influences = array_view(ptr::addr_of!((*skel).debug_verts));
            debug.weapon_bone = (*skel).weapon_bone_index;
            debug.weapon_coords = (*skel).classic_weapon_coords;
        }
        Ok(())
    }

    fn draw_line(&mut self, line: &LodLine) -> Result<(), RenderError> {
        self.stat_result(unsafe {
            crate::render_device_owner::draw_3d_line(
                self.access,
                self.device,
                self.frame,
                line.color,
                line.flags,
                line.a,
                line.b,
            )
        })
    }
    fn draw_screen_line(&mut self, line: &LodLine) -> Result<(), RenderError> {
        self.stat_result(unsafe {
            crate::render_device_owner::draw_2d_line(
                self.access,
                self.device,
                self.frame,
                line.color,
                line.flags,
                line.a,
                line.b,
            )
        })
    }
    fn finish_wireframe(&mut self) -> Result<(), RenderError> {
        self.stat_finish(stat_mesh(), &self.mesh_started);
        Ok(())
    }
    fn begin_material_batch(&mut self) -> Result<(), RenderError> {
        if unsafe { (*self.mesh).base.textures.num } > 16 {
            return self.fail("LOD mesh has more than 16 textures");
        }
        self.texture_started.replace(self.stat_start(stat_tmap()));
        Ok(())
    }
    fn mesh_texture(&mut self, index: i32, texture: &mut LodTexture) -> Result<(), RenderError> {
        let object = self.mesh_texture_ptr(index)?;
        texture.object = object;
        texture.info = Self::texture_info_ptr(index as usize);
        unsafe {
            (*mesh_shared::storage()).textures[index as usize] = object.cast();
        }
        Ok(())
    }
    fn resolve_mesh_texture(&mut self, index: i32, texture: &mut LodTexture) -> Result<(), RenderError> {
        let time = unsafe { i64::from_ne_bytes((*self.viewport).current_time) };
        let object =
            self.stat_result(unsafe { crate::texture_owner::get(self.access, texture.object, time) })?;
        texture.object = object;
        let lod_set = unsafe { (*object).lod_set as usize };
        if lod_set >= unsafe { (*self.client).texture_lod_set.len() } {
            return self.fail("Texture LOD set index is out of range");
        }
        texture.lod = unsafe { (*self.client).texture_lod_set[lod_set] };
        unsafe {
            (*mesh_shared::storage()).textures[index as usize] = object.cast();
        }
        Ok(())
    }
    fn lock_mesh_texture(&mut self, index: i32, texture: &mut LodTexture) -> Result<(), RenderError> {
        if !(0..16).contains(&index) {
            return self.fail("LOD mesh texture index is out of range");
        }
        let info = Self::texture_info_ptr(index as usize);
        let time = unsafe { i64::from_ne_bytes((*self.viewport).current_time) };
        let result = unsafe {
            crate::texture_owner::lock(self.access, texture.object, info, time, texture.lod, self.device)
        };
        self.stat_result(result)?;
        let shared = unsafe { &*info.cast::<MeshTextureInfo>() };
        texture.info = info;
        texture.u_scale = shared.u_scale;
        texture.v_scale = shared.v_scale;
        texture.u_size = shared.u_size;
        texture.v_size = shared.v_size;
        self.locked_textures |= 1 << index;
        Ok(())
    }
    fn finish_material_preparation(&mut self) -> Result<(), RenderError> {
        self.stat_finish(stat_tmap(), &self.texture_started);
        Ok(())
    }
    fn lock_environment(&mut self, texture: &mut *mut UTexture) -> Result<(), RenderError> {
        if (*texture).is_null() {
            return self.fail("LOD environment texture is null");
        }
        self.environment = *texture;
        self.texture_started.replace(self.stat_start(stat_tmap()));
        let info = Self::environment_info_ptr();
        let time = unsafe { i64::from_ne_bytes((*self.viewport).current_time) };
        let result =
            unsafe { crate::texture_owner::lock(self.access, self.environment, info, time, -1, self.device) };
        self.stat_result(result)?;
        Ok(())
    }
    fn setup_actor_lighting(&mut self, flags: &mut u32) -> Result<(), RenderError> {
        *self.light_setup_started.borrow_mut() = self.stat_start(stat_light_setup());
        let lighting_actor = unsafe { (*self.sprite).actor.cast::<AActor>() };
        let setup_actor = || unsafe {
            crate::render_owner::lighting::setup_actor(
                self.access,
                self.frame,
                lighting_actor,
                (*self.sprite).leaf_lights.cast(),
                (*self.sprite).volumetrics.cast(),
            )
        };
        let result = if let Some(trace) = self.trace {
            let lighting_actor_index = unsafe { lighting_actor.as_ref().map(|actor| actor.index) };
            eprintln!(
                "ron_render stage=light_setup trace={trace:?} lighting_actor_index={lighting_actor_index:?}"
            );
            crate::render_owner::lighting::with_ron_trace(trace, setup_actor)
        } else {
            setup_actor()
        };
        let (setup_flags, setup) = match result {
            Ok(value) => value,
            Err(error) => {
                self.record(error);
                return Err(RenderError);
            }
        };
        *flags |= setup_flags;
        *self.light_setup.borrow_mut() = Some(setup);
        self.stat_finish(stat_light_setup(), &self.light_setup_started);
        Ok(())
    }
    fn begin_vertex_lighting(&mut self) -> Result<(), RenderError> {
        self.light_started.replace(self.stat_start(stat_light()));
        Ok(())
    }
    fn light_and_fog(&mut self, vertex: &mut LodLightVertex, flags: u32) -> Result<(), RenderError> {
        if vertex.sample.is_null() {
            return self.fail("LOD light vertex has no sample");
        }
        // SAFETY: the policy passes a live scratch vertex allocated for this draw.
        let sample = unsafe { &mut *vertex.sample };
        let mut fog = hp2_render::light::FogVertex {
            point: sample.transform.point,
            normal: FVector { x: sample.normal.x, y: sample.normal.y, z: sample.normal.z },
            light: [sample.light.x, sample.light.y, sample.light.z, sample.light.w],
            fog: [sample.fog.x, sample.fog.y, sample.fog.z, sample.fog.w],
        };
        self.light_and_fog_rust(&mut fog, flags)?;
        sample.light = FPlane { x: fog.light[0], y: fog.light[1], z: fog.light[2], w: fog.light[3] };
        sample.fog = FPlane { x: fog.fog[0], y: fog.fog[1], z: fog.fog[2], w: fog.fog[3] };
        Ok(())
    }
    fn light_and_fog_rust(
        &mut self,
        vertex: &mut hp2_render::light::FogVertex,
        flags: u32,
    ) -> Result<bool, RenderError> {
        let trace = self.trace;
        let vertex_index = self.trace_vertex;
        if let Some(trace) = trace {
            self.trace_vertex = self.trace_vertex.wrapping_add(1);
            eprintln!(
                "ron_render stage=vertex_pre trace={trace:?} vertex={vertex_index} flags={flags:08x} point_bits={:08x?} normal_bits={:08x?} light_bits={:08x?} fog_bits={:08x?}",
                [vertex.point.x.to_bits(), vertex.point.y.to_bits(), vertex.point.z.to_bits()],
                [vertex.normal.x.to_bits(), vertex.normal.y.to_bits(), vertex.normal.z.to_bits()],
                vertex.light.map(f32::to_bits),
                vertex.fog.map(f32::to_bits)
            );
        }
        let result =
            self.stat_result(crate::render_owner::lighting::light_and_fog(self.access, vertex, flags));
        if let (Some(trace), Ok(lit)) = (trace, &result) {
            eprintln!(
                "ron_render stage=vertex_post trace={trace:?} vertex={vertex_index} lit={lit} light_bits={:08x?} fog_bits={:08x?}",
                vertex.light.map(f32::to_bits),
                vertex.fog.map(f32::to_bits)
            );
        }
        result
    }
    fn record_visible_faces(&mut self, count: i32) -> Result<(), RenderError> {
        self.stat_add(|s| unsafe { ptr::addr_of_mut!((*s).mesh_poly_count) }, count);
        Ok(())
    }
    fn finish_actor_lighting(&mut self) -> Result<(), RenderError> {
        self.stat_finish(stat_light(), &self.light_started);
        self.finish_lighting()
    }
    fn begin_texture_rendering(&mut self) -> Result<(), RenderError> {
        self.texture_started.replace(self.stat_start(stat_tmap()));
        Ok(())
    }
    fn unlock_mesh_texture(&mut self, index: i32) -> Result<(), RenderError> {
        if !(0..16).contains(&index) {
            return self.fail("LOD mesh texture index is out of range");
        }
        if self.locked_textures & (1 << index) != 0 {
            let texture = unsafe { (*mesh_shared::storage()).textures[index as usize] }.cast::<UTexture>();
            let info = Self::texture_info_ptr(index as usize);
            let result = unsafe { crate::texture_owner::unlock(self.access, texture, info) };
            self.stat_result(result)?;
            self.locked_textures &= !(1 << index);
        }
        Ok(())
    }
    fn release_wire_vertices(&mut self) -> Result<(), RenderError> {
        Ok(())
    }
    fn uses_rust_light_manager(&mut self) -> Result<bool, RenderError> {
        Ok(true)
    }
    fn unlock_environment(&mut self, texture: &mut *mut UTexture) -> Result<(), RenderError> {
        if !self.environment.is_null() {
            let info = Self::environment_info_ptr();
            let result = unsafe { crate::texture_owner::unlock(self.access, self.environment, info) };
            self.stat_result(result)?;
            self.environment = ptr::null_mut();
        }
        self.stat_finish(stat_tmap(), &self.texture_started);
        *texture = ptr::null_mut();
        Ok(())
    }
    fn finish_mesh_draw(&mut self) -> Result<(), RenderError> {
        self.finish_lighting()?;
        self.stat_finish(stat_mesh(), &self.mesh_started);
        self.stat_add(|s| unsafe { ptr::addr_of_mut!((*s).mesh_count) }, 1);
        Ok(())
    }
    fn animation_sequence(
        &mut self,
        owner: LodAnimationOwner,
        anim: &mut hp2_render::mesh_lod_pipeline::LodAnim,
    ) -> Result<(), RenderError> {
        let anim_owner = if owner == LodAnimationOwner::Owner {
            unsafe { (*self.actor).owner.cast::<AActor>() }
        } else {
            self.actor
        };
        let anim_owner = if anim_owner.is_null() { self.actor } else { anim_owner };
        self.animation_owner.set(anim_owner);
        let name = unsafe { i32::from_ne_bytes((*anim_owner).anim_sequence) };
        anim.has_sequence = i32::from(name != 0);
        Ok(())
    }
    fn animation_details(
        &mut self,
        kind: LodAnimationKind,
        anim: &mut hp2_render::mesh_lod_pipeline::LodAnim,
    ) -> Result<(), RenderError> {
        let owner = self.animation_owner.get();
        let owner = if owner.is_null() { self.actor } else { owner };
        let name = unsafe { i32::from_ne_bytes((*owner).anim_sequence) };
        let sequence = if kind == LodAnimationKind::Skeletal {
            let animation = unsafe { (*owner).skel_anim.cast::<UAnimation>() };
            if animation.is_null() {
                None
            } else {
                let (seqs, count) = self
                    .array::<crate::mesh::AnimSeqRaw>(
                        unsafe { ptr::addr_of!((*animation).anim_seqs) },
                        "Invalid skeletal animation sequence array",
                    )
                    .map_err(|error| {
                        self.record(error);
                        RenderError
                    })?;
                if count == 0 {
                    None
                } else {
                    unsafe {
                        std::slice::from_raw_parts(seqs, count)
                            .iter()
                            .find(|sequence| sequence.name == name)
                            .copied()
                    }
                }
            }
        } else {
            let (seqs, count) = self
                .array::<crate::mesh::AnimSeqRaw>(
                    unsafe { ptr::addr_of!((*self.mesh).base.anim_seqs) },
                    "Invalid LOD animation sequence array",
                )
                .map_err(|error| {
                    self.record(error);
                    RenderError
                })?;
            if count == 0 {
                None
            } else {
                unsafe {
                    std::slice::from_raw_parts(seqs, count)
                        .iter()
                        .find(|sequence| sequence.name == name)
                        .copied()
                }
            }
        };
        anim.found_sequence = i32::from(sequence.is_some());
        anim.frames = sequence.map_or(0, |sequence| sequence.num_frames);
        anim.frame = unsafe { (*owner).anim_frame };
        anim.stat_line = unsafe { (*self.render).stat_line };
        let canvas = unsafe { (*self.viewport).canvas.cast::<UCanvas>() };
        anim.canvas_height = if canvas.is_null() { 0 } else { unsafe { (*canvas).y } };
        Ok(())
    }
    fn draw_animation_stats(
        &mut self,
        vertex_count: i32,
        anim: &mut hp2_render::mesh_lod_pipeline::LodAnim,
    ) -> Result<(), RenderError> {
        let canvas = unsafe { (*self.viewport).canvas.cast::<UCanvas>() };
        if canvas.is_null() {
            return self.fail("LOD animation stats have no Canvas");
        }
        let actor_name = match self
            .access
            .name_text(unsafe { i32::from_ne_bytes((*self.actor.cast::<generated::UObject>()).name) })
        {
            Ok(name) => name,
            Err(error) => {
                return {
                    self.record(error);
                    Err(RenderError)
                };
            }
        };
        let owner = self.animation_owner.get();
        let owner = if owner.is_null() { self.actor } else { owner };
        let sequence_name = match self.access.name_text(unsafe { i32::from_ne_bytes((*owner).anim_sequence) })
        {
            Ok(name) => name,
            Err(error) => {
                return {
                    self.record(error);
                    Err(RenderError)
                };
            }
        };
        let elapsed = self
            .draw_started
            .borrow()
            .map_or(0, |start| hp2_core::unix_clock::cycles().wrapping_sub(start) as i32);
        let milliseconds = elapsed as f32 * hp2_core::unix_clock::seconds_per_cycle() * 1000.0;
        unsafe {
            (*canvas).cur_y = (*self.render).stat_line.wrapping_add(8) as f32;
            (*self.render).stat_line = (*canvas).cur_y as i32;
            (*canvas).color = if anim.tween != 0 { [215, 215, 255, 255] } else { [230, 230, 230, 255] };
        }
        let mut text = WideText::default();
        text.write_char(' ').and_then(|_| text.append_padded(&actor_name, 21)).map_err(|_| {
            self.record(RuntimeError::new("LOD animation stats text exceeds the source buffer"));
            RenderError
        })?;
        if anim.tween != 0 {
            text.write_str(" tween:").map_err(|_| {
                self.record(RuntimeError::new("LOD animation stats text exceeds the source buffer"));
                RenderError
            })?;
            text.append_padded(&sequence_name, 10).map_err(|_| {
                self.record(RuntimeError::new("LOD animation stats text exceeds the source buffer"));
                RenderError
            })?;
            write!(
                &mut text,
                " [  -> /{:2}] rate:{:4.2} verts:{:4} msec:{:4.2} alpha:{:4.2}",
                anim.frames,
                unsafe { (*owner).tween_rate },
                vertex_count,
                milliseconds,
                anim.alpha
            )
            .map_err(|_| {
                self.record(RuntimeError::new("LOD animation stats text exceeds the source buffer"));
                RenderError
            })?;
        } else {
            text.write_str("  anim:").map_err(|_| {
                self.record(RuntimeError::new("LOD animation stats text exceeds the source buffer"));
                RenderError
            })?;
            text.append_padded(&sequence_name, 10).map_err(|_| {
                self.record(RuntimeError::new("LOD animation stats text exceeds the source buffer"));
                RenderError
            })?;
            write!(
                &mut text,
                " [{:5.2}/{:2}] rate:{:4.2} verts:{:4} msec:{:4.2}",
                anim.frame,
                anim.frames,
                unsafe { (*owner).anim_rate },
                vertex_count,
                milliseconds
            )
            .map_err(|_| {
                self.record(RuntimeError::new("LOD animation stats text exceeds the source buffer"));
                RenderError
            })?;
        }
        text.write_str("\n").map_err(|_| {
            self.record(RuntimeError::new("LOD animation stats text exceeds the source buffer"));
            RenderError
        })?;
        text.units[text.len] = 0;
        let font = unsafe { (*canvas).small_font.cast() };
        self.stat_result(unsafe {
            crate::canvas_owner::wrapped_printf(self.access, canvas, font, false, &text.units[..=text.len])
        })
    }
}

struct WideText {
    units: [u16; 512],
    len: usize,
}
impl Default for WideText {
    fn default() -> Self {
        Self { units: [0; 512], len: 0 }
    }
}
impl fmt::Write for WideText {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        for ch in value.chars() {
            self.write_char(ch)?;
        }
        Ok(())
    }
}
impl WideText {
    fn write_char(&mut self, value: char) -> fmt::Result {
        let mut encoded = [0; 2];
        for unit in value.encode_utf16(&mut encoded).iter().copied() {
            if self.len + 1 >= self.units.len() {
                return Err(fmt::Error);
            }
            self.units[self.len] = unit;
            self.len += 1;
        }
        Ok(())
    }
    fn append_padded(&mut self, units: &[u32], width: usize) -> fmt::Result {
        let count = units.iter().take_while(|unit| **unit != 0).count();
        for _ in count..width {
            self.write_char(' ')?;
        }
        for &unit in units.iter().take(count) {
            self.write_char(char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER))?;
        }
        Ok(())
    }
}

pub(super) struct CoreFrameCache<'a, 'b> {
    access: CoreAccess<'a>,
    cache: &'b mut hp2_core::cache_owner::CacheOwner,
    error: Option<RuntimeError>,
    fallback: Option<Vec<u8>>,
}
impl<'a, 'b> CoreFrameCache<'a, 'b> {
    pub(super) fn new(access: CoreAccess<'a>, cache: &'b mut hp2_core::cache_owner::CacheOwner) -> Self {
        Self { access, cache, error: None, fallback: None }
    }

    pub(super) fn take_error(&mut self) -> Option<RuntimeError> {
        self.error.take()
    }

    fn allocation_failure(&mut self, len: usize) -> crate::mesh::CacheBlock {
        let mut bytes = vec![0u8; len];
        let data = bytes.as_mut_ptr();
        self.fallback = Some(bytes);
        crate::mesh::CacheBlock { ptr: data, len, item: ptr::null_mut() }
    }
}
impl crate::mesh::FrameCache for CoreFrameCache<'_, '_> {
    fn get(&mut self, id: u64, len: usize) -> Option<crate::mesh::CacheBlock> {
        unsafe { self.cache.get(self.access, id, 16) }.map(|(ptr, item)| crate::mesh::CacheBlock {
            ptr,
            len,
            item: item.cast(),
        })
    }
    fn create(&mut self, id: u64, len: usize) -> crate::mesh::CacheBlock {
        let Ok(size) = i32::try_from(len) else {
            self.error = Some(RuntimeError::new("LOD frame cache allocation exceeds engine limits"));
            return self.allocation_failure(len);
        };
        match unsafe { self.cache.create(self.access, id, size, 16, 0) } {
            Ok((ptr, item)) => crate::mesh::CacheBlock { ptr, len, item: item.cast() },
            Err(error) => {
                self.error = Some(error);
                self.allocation_failure(len)
            }
        }
    }
    fn flush(&mut self, id: u64) {
        if let Err(error) = self.cache.flush(self.access, id, u32::MAX, 0) {
            self.error = Some(error);
        }
    }
    fn unlock(&mut self, block: crate::mesh::CacheBlock) {
        if !block.item.is_null()
            && let Err(error) = unsafe { self.cache.unlock(self.access, block.item.cast()) }
        {
            self.error = Some(error);
        }
    }
}

unsafe fn load_mesh_arrays(access: CoreAccess<'_>, mesh: *mut ULodMesh) -> RuntimeResult<()> {
    unsafe {
        let mesh = ptr::addr_of_mut!((*mesh).base);
        let verts = ptr::addr_of_mut!((*mesh).verts);
        let tris = ptr::addr_of_mut!((*mesh).tris);
        let connects = ptr::addr_of_mut!((*mesh).connects);
        let links = ptr::addr_of_mut!((*mesh).vert_links);
        for (base, offset, loader, archive, position) in [
            (
                verts.cast::<u8>(),
                generated::TLazyMeshVerts::TARRAY_FMESHVERT_OFFSET,
                generated::TLazyMeshVerts::FLAZYLOADER_OFFSET,
                ptr::addr_of_mut!((*verts).saved_ar),
                ptr::addr_of_mut!((*verts).saved_pos),
            ),
            (
                tris.cast::<u8>(),
                generated::TLazyMeshTris::TARRAY_FMESHTRI_OFFSET,
                generated::TLazyMeshTris::FLAZYLOADER_OFFSET,
                ptr::addr_of_mut!((*tris).saved_ar),
                ptr::addr_of_mut!((*tris).saved_pos),
            ),
            (
                connects.cast::<u8>(),
                generated::TLazyMeshConnects::TARRAY_FMESHVERTCONNECT_OFFSET,
                generated::TLazyMeshConnects::FLAZYLOADER_OFFSET,
                ptr::addr_of_mut!((*connects).saved_ar),
                ptr::addr_of_mut!((*connects).saved_pos),
            ),
            (
                links.cast::<u8>(),
                generated::TLazyMeshLinks::TARRAY_INT_OFFSET,
                generated::TLazyMeshLinks::FLAZYLOADER_OFFSET,
                ptr::addr_of_mut!((*links).saved_ar),
                ptr::addr_of_mut!((*links).saved_pos),
            ),
        ] {
            let slots = hp2_core::lazy_array::LazyArraySlots {
                array: base.add(offset).cast(),
                loader: base.add(loader).cast(),
                saved_archive: archive,
                saved_position: position,
            };
            hp2_core::lazy_array::lazy_array_load(access, slots)?;
        }
    }
    Ok(())
}

fn array_view(raw: *const generated::TArrayRaw) -> LodArrayView {
    unsafe { LodArrayView { data: ptr::addr_of!((*raw).data).cast(), len: ptr::addr_of!((*raw).num) } }
}

/// Draws an actor's LOD mesh through the callback-free typed Core renderer.
///
/// # Safety
/// All pointers must be live canonical renderer, frame, sprite, actor, and mesh records.
pub(super) unsafe fn draw_lod_mesh(
    access: CoreAccess<'_>,
    render: *mut URender,
    frame: *mut FSceneNode,
    sprite: *mut FDynamicSprite,
    actor: *mut AActor,
    coords: *const FCoords,
    flags: u32,
) -> RuntimeResult<()> {
    unsafe { draw_actor_mesh(access, render, frame, sprite, actor, coords, flags, false) }
}

pub(super) unsafe fn draw_skeletal_mesh(
    access: CoreAccess<'_>,
    render: *mut URender,
    frame: *mut FSceneNode,
    sprite: *mut FDynamicSprite,
    actor: *mut AActor,
    coords: *const FCoords,
    flags: u32,
) -> RuntimeResult<()> {
    unsafe { draw_actor_mesh(access, render, frame, sprite, actor, coords, flags, true) }
}

unsafe fn draw_actor_mesh(
    access: CoreAccess<'_>,
    render: *mut URender,
    frame: *mut FSceneNode,
    sprite: *mut FDynamicSprite,
    actor: *mut AActor,
    coords: *const FCoords,
    flags: u32,
    skeletal: bool,
) -> RuntimeResult<()> {
    unsafe {
        if render.is_null() || frame.is_null() || sprite.is_null() || actor.is_null() || coords.is_null() {
            return Err(RuntimeError::new("Invalid canonical LOD mesh draw arguments"));
        }
        let mesh_object = { (*actor).mesh.cast::<generated::UObject>() };
        if mesh_object.is_null() {
            return Err(RuntimeError::new("LOD mesh draw requires a mesh"));
        }
        let skeletal_class = access.native_class("Engine.SkeletalMesh")?;
        let actual_skeletal = hp2_core::object_model::is_a(mesh_object.cast(), skeletal_class.cast());
        if skeletal != actual_skeletal {
            return Err(RuntimeError::new(if skeletal {
                "Skeletal mesh draw requires a USkeletalMesh"
            } else {
                "LOD mesh draw received a USkeletalMesh"
            }));
        }
        let mesh = mesh_object.cast::<ULodMesh>();
        {
            load_mesh_arrays(access, mesh)?;
        }
        let viewport = { (*frame).viewport.cast::<UViewport>() };
        if viewport.is_null() {
            return Err(RuntimeError::new("LOD mesh draw has no viewport"));
        }
        let device = { (*viewport).ren_dev.cast::<generated::URenderDevice>() };
        if device.is_null() {
            return Err(RuntimeError::new("LOD mesh draw has no render device"));
        }
        let engine_object = { (*render).base.engine.cast::<generated::UEngine>() };
        let client =
            if engine_object.is_null() { ptr::null_mut() } else { (*engine_object).client.cast::<UClient>() };
        if client.is_null() {
            return Err(RuntimeError::new("LOD mesh draw has no Engine client"));
        }
        let engine = access
            .owner_context::<crate::core_owner::EngineState>()
            .ok_or_else(|| RuntimeError::new("LOD mesh draw has no Engine owner"))?;
        let memory = engine.memory.as_ptr().cast::<c_void>();
        let mark = { engine.memory.mark() };
        struct MarkGuard<'a> {
            memory: &'a hp2_core::mem_owner::MemStackOwner,
            mark: FMemMark,
        }
        impl Drop for MarkGuard<'_> {
            fn drop(&mut self) {
                unsafe {
                    self.memory.pop(&self.mark);
                }
            }
        }
        let _mark = MarkGuard { memory: &engine.memory, mark };
        let mut live = LodLiveState {
            selected: { i32::from((*actor).b_selected()) },
            two_sided_bias: { i32::from((*actor).b_two_sided_bias()) },
            curvy: { i32::from((*actor).b_mesh_curvy()) },
            anim_by_owner: { i32::from((*actor).b_anim_by_owner()) },
            has_owner: { i32::from(!(*actor).owner.is_null()) },
            ortho: {
                i32::from((*viewport).actor.cast::<generated::APlayerPawn>().as_ref().is_some_and(|a| {
                    (generated::ENGINE_REN_ORTHXY..=generated::ENGINE_REN_ORTHYZ).contains(&a.rend_map)
                }))
            },
            collision_height: {
                (*sprite).actor.cast::<AActor>().as_ref().map_or(0.0, |a| a.collision_height)
            },
            world_lod: { (*client).texture_lod_set[generated::ENGINE_LODSET_WORLD as usize] },
            recommended_lod: { (*device).recommended_lod },
            texture_count: { (*mesh).base.textures.num },
        };
        let mut shared_error = 0;
        let shared_geometry = MeshSharedGeometry {
            frame: frame.cast(),
            span: { (*sprite).span_buffer.cast() },
            clip: [
                { ptr::addr_of!((*frame).prj_xm) },
                { ptr::addr_of!((*frame).prj_xp) },
                { ptr::addr_of!((*frame).prj_ym) },
                { ptr::addr_of!((*frame).prj_yp) },
            ],
            projection: { ptr::addr_of!((*frame).proj.z) },
            screen: [
                { ptr::addr_of!((*frame).fx15) },
                { ptr::addr_of!((*frame).fy15) },
                { ptr::addr_of!((*frame).fx) },
                { ptr::addr_of!((*frame).fy) },
            ],
            near_clip: { ptr::addr_of!((*frame.cast::<hp2_abi::render_scene::FSceneNode>()).near_clip) },
            uncoords: { ptr::addr_of!((*frame).uncoords) },
        };
        let shared = mesh_shared::MeshSharedState {
            geometry: shared_geometry,
            memory,
            memory_error: &mut shared_error,
            alignment: 8,
            slow_checks: cfg!(debug_assertions),
        };
        let stats = engine.render_graph.stats_ptr();
        let light_count_stat = if generated::ENGINE_BUILD_STATS == 0 || stats.is_null() {
            ptr::null_mut()
        } else {
            { ptr::addr_of_mut!((*stats).mesh_vert_light_count) }
        };
        let mut state: LodDrawState = { mem::zeroed() };
        let faces = { ptr::addr_of!((*mesh).faces) };
        let special_faces = { ptr::addr_of!((*mesh).special_faces) };
        let wedges = { ptr::addr_of!((*mesh).wedges) };
        let materials = { ptr::addr_of!((*mesh).materials) };
        let levels = { ptr::addr_of!((*mesh).face_level) };
        let collapse_points = { ptr::addr_of!((*mesh).collapse_point_thus) };
        let collapse_wedges = { ptr::addr_of!((*mesh).collapse_wedge_thus) };
        let live_ptr = &mut live as *mut LodLiveState;
        let mut shared_stage = 0;
        state.light_count_stat = light_count_stat;
        state.live = live_ptr;
        state.shared = shared;
        state.shared_stage = &mut shared_stage;
        state.span = ptr::addr_of!((*sprite).span_buffer).cast();
        state.faces = array_view(faces);
        state.special_faces = array_view(special_faces);
        state.wedges = array_view(wedges);
        state.materials = array_view(materials);
        state.levels = array_view(levels);
        state.collapse_points = array_view(collapse_points);
        state.collapse_wedges = array_view(collapse_wedges);
        state.model_verts = (*mesh).model_verts;
        state.special_verts = { ptr::addr_of!((*mesh).special_verts) };
        state.collapse_count = (*mesh).collapse_point_thus.num;
        state.lod_min = (*mesh).lod_min_verts;
        state.lod_strength = (*mesh).lod_strength;
        state.lod_bias = (*actor).lod_bias;
        state.global_lod = (*render).global_shape_lod;
        state.global_adjust = (*render).global_shape_lod_adjust;
        state.rect = [(*sprite).x1, (*sprite).y1, (*sprite).x2, (*sprite).y2];
        state.fx = (*frame).fx;
        if HIGH_DETAIL_MODELS.load(std::sync::atomic::Ordering::Relaxed) {
            // Fixed mode at full vertex count: every mesh keeps all its detail.
            state.mode = &FULL_DETAIL_LOD_MODE;
            state.fix = 1.0;
        } else {
            state.mode = { ptr::addr_of!((*render).shape_lod_mode) };
            state.fix = (*render).shape_lod_fix;
        }
        state.morph = { ptr::addr_of!((*mesh).lod_morph) };
        state.morph_enabled = 0;
        state.wire = (*render).wire_show as i32;
        state.rend_wire = i32::from(
            (*viewport).actor.cast::<generated::APlayerPawn>().as_ref().is_some_and(|a| a.rend_map == 1),
        );
        state.skeletal = i32::from(skeletal);
        state.bones = ptr::addr_of!((*render).bone_show).cast::<i32>();
        state.blend = ptr::addr_of!((*render).blend_show).cast::<i32>();
        state.software = i32::from((*device).span_based != 0);
        state.not_weapon = i32::from((*actor).owner != (*viewport).actor);
        let editor = i32::from(access.process_mode().is_editor);
        state.editor = &editor;
        state.anim_stats = ptr::addr_of!((*render).anim_stats).cast::<i32>();
        state.scale_glow = { ptr::addr_of!((*actor).scale_glow) };
        state.ambient_glow = { ptr::addr_of!((*actor).ambient_glow) };
        state.fatness = { ptr::addr_of!((*actor).fatness) };
        state.opacity = { ptr::addr_of!((*actor).opacity) };
        state.mirror = { ptr::addr_of!((*frame.cast::<hp2_abi::render_scene::FSceneNode>()).mirror) };
        state.clip = [
            { ptr::addr_of!((*frame).prj_xm) },
            { ptr::addr_of!((*frame).prj_xp) },
            { ptr::addr_of!((*frame).prj_ym) },
            { ptr::addr_of!((*frame).prj_yp) },
        ];
        state.projection = { ptr::addr_of!((*frame).proj.z) };
        state.screen = [
            { ptr::addr_of!((*frame).fx15) },
            { ptr::addr_of!((*frame).fy15) },
            { ptr::addr_of!((*frame).fx2) },
            { ptr::addr_of!((*frame).fy2) },
        ];
        state.coords = coords;
        state.debug_coords = { ptr::addr_of!((*frame).coords) };
        state.location = { ptr::addr_of!((*actor).location) };
        state.flags = flags;
        let storage = mesh_shared::storage();
        state.u_scale = { ptr::addr_of_mut!((*storage).u_scale) };
        state.v_scale = { ptr::addr_of_mut!((*storage).v_scale) };
        state.influences = LodArrayView { data: ptr::null(), len: ptr::null() };
        state.weapon_bone = -1;
        state.weapon_coords = (*frame).coords;
        let graph = super::super::super::state(access)?;
        state.randoms = graph.random_values_ptr();
        state.owner = actor;
        let trace = if crate::render_owner::lighting::ron_trace_enabled() {
            let replay_frame = if !engine_object.is_null()
                && access
                    .native_class("Engine.GameEngine")
                    .ok()
                    .is_some_and(|class| hp2_core::object_model::is_a(engine_object.cast(), class.cast()))
            {
                // SAFETY: the runtime class check above establishes the UGameEngine layout.
                let replay = { &(*engine_object.cast::<generated::UGameEngine>()).replay };
                (!replay.file_ar.is_null() && replay.b_recording == 0).then_some(replay.frame_num)
            } else {
                None
            };
            crate::render_owner::lighting::ron_trace_draw(
                access,
                actor,
                (*viewport).frame_count,
                replay_frame,
            )
        } else {
            None
        };
        if let Some(trace) = trace {
            // Record the inputs, not a second LOD calculation, before any draw callback.
            eprintln!(
                "ron_render stage=lod_inputs trace={trace:?} model_verts={} collapse_count={} lod_min={} lod_strength_bits={:08x} lod_bias_bits={:08x} global_lod_bits={:08x} global_adjust_bits={:08x} rect={:?} fx_bits={:08x} mode={} fix_bits={:08x}",
                state.model_verts,
                state.collapse_count,
                state.lod_min,
                state.lod_strength.to_bits(),
                state.lod_bias.to_bits(),
                state.global_lod.to_bits(),
                state.global_adjust.to_bits(),
                state.rect,
                state.fx.to_bits(),
                { *state.mode },
                state.fix.to_bits()
            );
        }
        let mut ops = CoreLodDrawOps {
            access,
            render,
            frame,
            sprite,
            actor,
            mesh,
            viewport,
            device,
            client,
            state: &mut state,
            error: RefCell::new(None),
            light_setup: RefCell::new(None),
            texture_started: RefCell::new(None),
            trace,
            trace_vertex: 0,
            mesh_started: RefCell::new(None),
            frame_started: RefCell::new(None),
            light_started: RefCell::new(None),
            light_setup_started: RefCell::new(None),
            draw_started: RefCell::new(None),
            animation_owner: Cell::new(actor),
            environment: ptr::null_mut(),
            locked_textures: 0,
            debug_pivots: RefCell::new(Vec::new()),
            debug_parents: RefCell::new(Vec::new()),
            debug_influences: RefCell::new(Vec::new()),
            debug_original: RefCell::new(None),
        };
        let result = { mesh_lod_pipeline::draw_with_ops(&mut state, &mut ops) };
        if let Some(trace) = ops.trace {
            eprintln!(
                "ron_render stage=draw_end trace={trace:?} result={}",
                if result.is_ok() { "ok" } else { "error" }
            );
        }
        if let Some(error) = ops.take_error() {
            return Err(error);
        }
        result.map_err(|_| RuntimeError::new("Canonical typed LOD mesh draw failed"))
    }
}
