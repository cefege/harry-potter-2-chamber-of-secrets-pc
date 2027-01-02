//! Scene helper frames: world, mirror and portal frame setup over span buffers.

use super::{Hp2SceneStackServices, allocate_stack};
use crate::RenderError;
use crate::span::{self, SpanAlloc};
use hp2_abi::render_scene::{FSceneNode, FScreenBounds, TArrayRaw};
use hp2_abi::render_span::{FMemMark, FSpanBuffer};
use hp2_abi::{FCoords, FPlane, FVector};
use hp2_core::math::coords_transpose;
use hp2_core::mem;
use std::{
    ffi::c_void,
    mem::{MaybeUninit, size_of},
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    ptr,
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2ScenePipelineHelperActor {
    pub actor: *mut c_void,
    pub target: *mut c_void,
    pub canvas: *mut c_void,
    pub admin: i32,
    pub no_cheating: i32,
    pub behind: i32,
    pub show_flags: u32,
}
#[repr(C)]
pub struct Hp2ScenePipelineHelperFrames {
    pub context: *mut c_void,
    pub memory: Hp2SceneStackServices,
    pub scene_count: *mut i32,
    pub master_marks: [*mut FMemMark; 3],
    pub stacks: [*mut c_void; 4],
    pub frame_stamp: *mut i32,
    pub ugly_flags: *mut u32,
    pub mover_rejects: *mut i32,
    pub editor: *const i32,
    pub show_actors: u32,
    pub dyn_light: i32,
    pub viewport: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32, *mut i32, *mut *mut c_void) -> i32,
    pub location: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut FVector) -> i32,
    pub rotation: unsafe extern "C" fn(*mut c_void, *mut c_void, i32, i32) -> i32,
    pub fog_get: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32) -> i32,
    pub fog_set: unsafe extern "C" fn(*mut c_void, *mut c_void, i32) -> i32,
    /// Native object lifetime only; storage already belongs to hp2-core.
    pub frame_construct: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    pub span_construct: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    pub coords: unsafe extern "C" fn(*mut c_void, *mut FSceneNode, *const FVector, *const c_void) -> i32,
    pub size: unsafe extern "C" fn(*mut c_void, *mut FSceneNode) -> i32,
    pub zone: unsafe extern "C" fn(*mut c_void, *mut c_void, *const FVector, *mut i32) -> i32,
    pub occlude_bsp: unsafe extern "C" fn(*mut c_void, *mut FSceneNode) -> i32,
    pub occlude_frame: unsafe extern "C" fn(*mut c_void, *mut FSceneNode) -> i32,
    pub draw_frame: unsafe extern "C" fn(*mut c_void, *mut FSceneNode) -> i32,
    pub add_surface: unsafe extern "C" fn(*mut c_void, *mut TArrayRaw, i32) -> i32,
    pub actor: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut Hp2ScenePipelineHelperActor) -> i32,
    pub render_mode: unsafe extern "C" fn(*mut c_void, *mut c_void, i32, i32) -> i32,
    pub audio_get: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    pub audio_render: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut FSceneNode) -> i32,
    pub mover_enabled: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    pub mover_report: unsafe extern "C" fn(*mut c_void, i32, i32) -> i32,
    pub overlays: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
    pub count_failure: unsafe extern "C" fn(*mut c_void) -> i32,
}
/// Core-owned inputs for the shared world orchestration policy.
pub struct WorldFrames {
    pub stacks: [*mut c_void; 4],
    pub frame_stamp: *mut i32,
    pub mover_rejects: *mut i32,
    pub editor: bool,
    pub show_actors: u32,
    pub dyn_light: i32,
}
/// Typed world-render operations supplied by Native or canonical Core.
///
/// # Safety
/// Implementations must access only live records and preserve the caller's frame scope.
pub trait WorldOps {
    type Error;

    /// Reads the viewport actor, target, canvas and cheat/show flags.
    ///
    /// # Safety
    /// `viewport` must be the live viewport of the frame passed to `world_with`.
    unsafe fn actor(&mut self, viewport: *mut c_void) -> Result<Hp2ScenePipelineHelperActor, Self::Error>;
    /// Forces the viewport's render mode and lighting.
    ///
    /// # Safety
    /// `viewport` must be the live viewport of the frame passed to `world_with`.
    unsafe fn render_mode(
        &mut self,
        viewport: *mut c_void,
        mode: i32,
        lighting: i32,
    ) -> Result<(), Self::Error>;
    /// Returns the engine audio subsystem, or null.
    ///
    /// # Safety
    /// Must be called inside the `world_with` scope; the returned pointer is valid only for it.
    unsafe fn audio(&mut self) -> Result<*mut c_void, Self::Error>;
    /// Lets the audio subsystem update from the frame being drawn.
    ///
    /// # Safety
    /// `audio` must be a non-null pointer just returned by `audio`, and `frame` the live
    /// master frame passed to `world_with`.
    unsafe fn render_audio(&mut self, audio: *mut c_void, frame: *mut FSceneNode) -> Result<(), Self::Error>;
    /// Runs occlusion for the master frame.
    ///
    /// # Safety
    /// `frame` must be the live master frame passed to `world_with`, with its stack marks held.
    unsafe fn occlude_frame(&mut self, frame: *mut FSceneNode) -> Result<(), Self::Error>;
    /// Draws the occluded master frame.
    ///
    /// # Safety
    /// `frame` must be the live master frame passed to `world_with`, with its stack marks held.
    unsafe fn draw_frame(&mut self, frame: *mut FSceneNode) -> Result<(), Self::Error>;
    /// Reports whether mover-reject debugging is enabled.
    ///
    /// # Safety
    /// Must be called inside the `world_with` scope while its services are live.
    unsafe fn mover_debug_enabled(&mut self) -> Result<bool, Self::Error>;
    /// Reports this frame's mover rejects.
    ///
    /// # Safety
    /// Must be called inside the `world_with` scope while its services are live.
    unsafe fn mover_report(&mut self, stamp: i32, rejects: i32) -> Result<(), Self::Error>;
    /// Saves and forces the overlay render flag.
    ///
    /// # Safety
    /// Must be called inside the `world_with` scope and be followed by `overlays_end`, even
    /// when `overlays` fails.
    unsafe fn overlays_begin(&mut self) -> Result<(), Self::Error>;
    /// Draws the view actor's HUD overlays.
    ///
    /// # Safety
    /// `actor` must be a live view actor and `canvas` the viewport's live canvas; the call must
    /// sit between `overlays_begin` and `overlays_end`.
    unsafe fn overlays(&mut self, actor: *mut c_void, canvas: *mut c_void) -> Result<(), Self::Error>;
    /// Restores the overlay render flag saved by `overlays_begin`.
    ///
    /// # Safety
    /// Must pair one earlier `overlays_begin` in the same `world_with` scope.
    unsafe fn overlays_end(&mut self) -> Result<(), Self::Error>;
}
struct WorldMarks<'a, A: SceneStackOps> {
    allocator: &'a A,
    stacks: [*mut c_void; 4],
    marks: [MaybeUninit<FMemMark>; 4],
    saved: [bool; 4],
}
impl<'a, A: SceneStackOps> WorldMarks<'a, A> {
    unsafe fn save(allocator: &'a A, stacks: [*mut c_void; 4]) -> WorldMarks<'a, A> {
        let mut guard =
            WorldMarks { allocator, stacks, marks: [MaybeUninit::uninit(); 4], saved: [false; 4] };
        for index in [2usize, 0, 1, 3] {
            unsafe {
                guard.allocator.mark_save(guard.stacks[index], guard.marks[index].as_mut_ptr());
            }
            guard.saved[index] = true;
        }
        guard
    }
}
impl<A: SceneStackOps> Drop for WorldMarks<'_, A> {
    fn drop(&mut self) {
        for index in [3usize, 1, 0, 2] {
            if self.saved[index] {
                unsafe { self.allocator.mark_pop(self.marks[index].assume_init_ref()) };
            }
        }
    }
}
/// Executes the source-ordered `URender::DrawWorld` scope over typed Native/Core ops.
///
/// # Safety
/// `frame`, service pointers, and the four stack pointers must remain valid until return.
pub unsafe fn world_with<A: SceneStackOps, O: WorldOps>(
    s: &WorldFrames,
    allocator: &A,
    ops: &mut O,
    frame: *mut FSceneNode,
) -> Result<(), O::Error> {
    let _marks = unsafe { WorldMarks::save(allocator, s.stacks) };
    unsafe {
        *s.frame_stamp = (*s.frame_stamp).wrapping_add(1);
        let viewport = (*frame).viewport;
        let first = ops.actor(viewport)?;
        if first.admin == 0 && first.no_cheating != 0 && !s.editor {
            ops.render_mode(viewport, s.dyn_light, 0)?;
        }
        let audio = ops.audio()?;
        if !audio.is_null() && !s.editor {
            ops.render_audio(audio, frame)?;
        }
        ops.occlude_frame(frame)?;
        ops.draw_frame(frame)?;
        let mover_debug = ops.mover_debug_enabled()?;
        let rejects = *s.mover_rejects;
        if mover_debug && rejects > 0 {
            ops.mover_report(*s.frame_stamp, rejects)?;
            *s.mover_rejects = 0;
        }
        let last = ops.actor(viewport)?;
        let overlay = if last.behind != 0 {
            ptr::null_mut()
        } else if !last.target.is_null() {
            last.target
        } else {
            last.actor
        };
        if !s.editor && !overlay.is_null() && last.show_flags & s.show_actors != 0 {
            ops.overlays_begin()?;
            let overlays = ops.overlays(overlay, last.canvas);
            let cleanup = ops.overlays_end();
            overlays?;
            cleanup?;
        }
    }
    Ok(())
}

struct NativeWorldOps<'a>(&'a Hp2ScenePipelineHelperFrames, bool);
impl WorldOps for NativeWorldOps<'_> {
    type Error = RenderError;

    unsafe fn actor(&mut self, viewport: *mut c_void) -> Result<Hp2ScenePipelineHelperActor, Self::Error> {
        let mut actor = MaybeUninit::<Hp2ScenePipelineHelperActor>::uninit();
        unsafe {
            ok((self.0.actor)(self.0.context, viewport, actor.as_mut_ptr()))?;
            Ok(actor.assume_init())
        }
    }
    unsafe fn render_mode(
        &mut self,
        viewport: *mut c_void,
        mode: i32,
        lighting: i32,
    ) -> Result<(), Self::Error> {
        unsafe { ok((self.0.render_mode)(self.0.context, viewport, mode, lighting)) }
    }
    unsafe fn audio(&mut self) -> Result<*mut c_void, Self::Error> {
        let mut audio = ptr::null_mut();
        unsafe {
            ok((self.0.audio_get)(self.0.context, &mut audio))?;
        }
        Ok(audio)
    }
    unsafe fn render_audio(&mut self, audio: *mut c_void, frame: *mut FSceneNode) -> Result<(), Self::Error> {
        unsafe { ok((self.0.audio_render)(self.0.context, audio, frame)) }
    }
    unsafe fn occlude_frame(&mut self, frame: *mut FSceneNode) -> Result<(), Self::Error> {
        unsafe { ok((self.0.occlude_frame)(self.0.context, frame)) }
    }
    unsafe fn draw_frame(&mut self, frame: *mut FSceneNode) -> Result<(), Self::Error> {
        unsafe { ok((self.0.draw_frame)(self.0.context, frame)) }
    }
    unsafe fn mover_debug_enabled(&mut self) -> Result<bool, Self::Error> {
        let mut enabled = 0;
        unsafe {
            ok((self.0.mover_enabled)(self.0.context, &mut enabled))?;
        }
        Ok(enabled != 0)
    }
    unsafe fn mover_report(&mut self, stamp: i32, rejects: i32) -> Result<(), Self::Error> {
        unsafe { ok((self.0.mover_report)(self.0.context, stamp, rejects)) }
    }
    unsafe fn overlays(&mut self, actor: *mut c_void, canvas: *mut c_void) -> Result<(), Self::Error> {
        unsafe { ok((self.0.overlays)(self.0.context, actor, canvas)) }
    }
    unsafe fn overlays_begin(&mut self) -> Result<(), Self::Error> {
        unsafe {
            self.1 = *self.0.ugly_flags & 1 != 0;
            *self.0.ugly_flags |= 1;
        }
        Ok(())
    }
    unsafe fn overlays_end(&mut self) -> Result<(), Self::Error> {
        unsafe {
            if self.1 {
                *self.0.ugly_flags |= 1;
            } else {
                *self.0.ugly_flags &= !1;
            }
        }
        Ok(())
    }
}
/// Typed Core-side input needed for master-frame creation and finish.
/// This is not an FFI record; the Native `Hp2ScenePipelineHelperFrames` ABI stays fixed.
pub struct MasterFrames {
    pub context: *mut c_void,
    pub scene_count: *mut i32,
    pub master_marks: [*mut FMemMark; 3],
    pub stacks: [*mut c_void; 4],
    pub viewport: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32, *mut i32, *mut *mut c_void) -> i32,
    pub frame_construct: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    pub span_construct: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    pub coords: unsafe extern "C" fn(*mut c_void, *mut FSceneNode, *const FVector, *const c_void) -> i32,
    pub zone: unsafe extern "C" fn(*mut c_void, *mut c_void, *const FVector, *mut i32) -> i32,
    pub count_failure: unsafe extern "C" fn(*mut c_void) -> i32,
}
fn ok(status: i32) -> Result<(), RenderError> {
    if status != 0 { Ok(()) } else { Err(RenderError) }
}
/// Scene-frame scratch allocation and mark operations for Native or canonical Core stacks.
///
/// # Safety
/// Stack pointers and marks belong to the active scene owner's live arenas; allocation
/// remains valid until the matching LIFO mark pop.
pub trait SceneStackOps {
    /// Allocates scene scratch memory on `stack`.
    ///
    /// # Safety
    /// `context` must be the scene owner's context and `stack` one of its live stacks; the
    /// returned `size` bytes are uninitialized and valid until the enclosing mark on `stack`
    /// is popped.
    unsafe fn push(
        &self,
        context: *mut c_void,
        stack: *mut c_void,
        size: usize,
        alignment: i32,
        kind: u32,
    ) -> Result<*mut u8, i32>;
    /// Records the current top of `stack` in `mark`.
    ///
    /// # Safety
    /// `stack` must be a live scene stack and `mark` must point to writable `FMemMark` storage;
    /// the mark must later be popped in LIFO order.
    unsafe fn mark_save(&self, stack: *mut c_void, mark: *mut FMemMark);
    /// Frees everything allocated on a stack since `mark` was saved.
    ///
    /// # Safety
    /// `mark` must come from `mark_save` on a still-live stack, not yet popped, and every
    /// later mark on that stack must already be popped.
    unsafe fn mark_pop(&self, mark: *const FMemMark);
}
struct NativeStackOps<'a>(&'a Hp2ScenePipelineHelperFrames);
impl SceneStackOps for NativeStackOps<'_> {
    unsafe fn push(
        &self,
        context: *mut c_void,
        stack: *mut c_void,
        size: usize,
        alignment: i32,
        kind: u32,
    ) -> Result<*mut u8, i32> {
        unsafe { allocate_stack(&self.0.memory, context, stack, size, alignment, kind) }
    }
    unsafe fn mark_save(&self, stack: *mut c_void, mark: *mut FMemMark) {
        unsafe { mem::mark_init(mark, stack.cast()) }
    }
    unsafe fn mark_pop(&self, mark: *const FMemMark) {
        unsafe { mem::mark_pop(&*mark) }
    }
}
struct Alloc<'a, A> {
    context: *mut c_void,
    allocator: &'a A,
}
// Publish the partially initialized header even when allocation fails.
impl<A: SceneStackOps> SpanAlloc for Alloc<'_, A> {
    unsafe fn push(&self, stack: *mut c_void, size: usize, align: usize) -> Result<*mut u8, i32> {
        unsafe { self.allocator.push(self.context, stack, size, align as i32, 0) }
    }
    unsafe fn mark_save(&self, stack: *mut c_void, mark: *mut FMemMark) {
        unsafe { self.allocator.mark_save(stack, mark) }
    }
    unsafe fn mark_pop(&self, mark: *mut FMemMark) {
        unsafe { self.allocator.mark_pop(mark) }
    }
    fn warn(&self, _: &str) {
        unreachable!("frame span operations do not warn")
    }
}
unsafe fn span_edit<A: SceneStackOps>(
    context: *mut c_void,
    allocator: &A,
    dst: *mut FSpanBuffer,
    initial: FSpanBuffer,
    f: impl FnOnce(&Alloc<'_, A>, &mut FSpanBuffer) -> Result<(), i32>,
) -> Result<(), RenderError> {
    let mut local = initial;
    let result = catch_unwind(AssertUnwindSafe(|| f(&Alloc { context, allocator }, &mut local)));
    unsafe {
        dst.write(local);
    }
    match result {
        Ok(result) => result.map_err(|_| RenderError),
        Err(e) => resume_unwind(e),
    }
}
unsafe fn scene_alloc<T, A: SceneStackOps>(
    context: *mut c_void,
    allocator: &A,
    stack: *mut c_void,
    construct: impl FnOnce(*mut c_void) -> Result<(), RenderError>,
) -> Result<*mut T, RenderError> {
    unsafe {
        let p = allocator
            .push(context, stack, size_of::<T>(), span::DEFAULT_ALIGNMENT as i32, 2)
            .map_err(|_| RenderError)?;
        construct(p.cast())?;
        Ok(p.cast())
    }
}
fn empty_span() -> FSpanBuffer {
    FSpanBuffer {
        start_y: 0,
        end_y: 0,
        valid_lines: 0,
        index: ptr::null_mut(),
        mem: ptr::null_mut(),
        mark: FMemMark { mem: ptr::null_mut(), top: ptr::null_mut(), saved_chunk: ptr::null_mut() },
    }
}
unsafe fn merge<A: SceneStackOps>(
    context: *mut c_void,
    allocator: &A,
    dst: *mut FSpanBuffer,
    src: *const FSpanBuffer,
) -> Result<(), RenderError> {
    let initial = unsafe { dst.read() };
    let source = unsafe { src.read() };
    unsafe { span_edit(context, allocator, dst, initial, |a, b| span::merge_with(a, b, &source)) }
}
/// Creates the master scene frame for `viewport` through the native frame services.
///
/// # Safety
/// `s` (its callbacks, `scene_count`, `master_marks` and `stacks`) and `viewport` must be
/// live, `rotation` must point to the rotator the `coords` callback reads, and `out` must be
/// writable. After success the caller must call `finish(s)` to pop the master marks.
pub unsafe fn master(
    s: &Hp2ScenePipelineHelperFrames,
    viewport: *mut c_void,
    location: FVector,
    rotation: *const c_void,
    out: *mut *mut FSceneNode,
) -> Result<(), RenderError> {
    let frames = MasterFrames {
        context: s.context,
        scene_count: s.scene_count,
        master_marks: s.master_marks,
        stacks: s.stacks,
        viewport: s.viewport,
        frame_construct: s.frame_construct,
        span_construct: s.span_construct,
        coords: s.coords,
        zone: s.zone,
        count_failure: s.count_failure,
    };
    unsafe { master_with(&frames, &NativeStackOps(s), viewport, location, rotation, out) }
}
struct MasterFrameGuard<'a, A: SceneStackOps> {
    services: &'a MasterFrames,
    allocator: &'a A,
    active: bool,
}
impl<A: SceneStackOps> Drop for MasterFrameGuard<'_, A> {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: this guard owns the matching increment and stack marks.
            let _ = unsafe { finish_with(self.services, self.allocator) };
        }
    }
}
/// Creates the master scene frame for `viewport` with a typed stack allocator.
///
/// # Safety
/// `s.scene_count`, `s.master_marks`, `s.stacks`, the `s` callbacks and `viewport` must be
/// live, `rotation` must point to the rotator `s.coords` reads, and `out` must be writable.
/// After success the caller must call `finish_with` with the same `s` and `allocator`.
pub unsafe fn master_with<A: SceneStackOps>(
    s: &MasterFrames,
    allocator: &A,
    viewport: *mut c_void,
    location: FVector,
    rotation: *const c_void,
    out: *mut *mut FSceneNode,
) -> Result<(), RenderError> {
    unsafe {
        *s.scene_count = (*s.scene_count).wrapping_add(1);
        if *s.scene_count == 1 {
            for i in 0..3 {
                allocator.mark_save(s.stacks[i], s.master_marks[i]);
            }
        }
        let mut cleanup = MasterFrameGuard { services: s, allocator, active: true };
        let result = (|| {
            let frame = scene_alloc::<FSceneNode, A>(s.context, allocator, s.stacks[2], |storage| {
                ok((s.frame_construct)(s.context, storage))
            })?;
            (*frame).viewport = viewport;
            let (mut x, mut y, mut level) = (0, 0, ptr::null_mut());
            ok((s.viewport)(s.context, viewport, &mut x, &mut y, &mut level))?;
            (*frame).x = x;
            (*frame).y = y;
            (*frame).xb = 0;
            (*frame).yb = 0;
            (*frame).level = level;
            (*frame).parent = ptr::null_mut();
            (*frame).sibling = ptr::null_mut();
            (*frame).child = ptr::null_mut();
            (*frame).i_surf = -1;
            (*frame).recursion = 0;
            (*frame).mirror = 1.0;
            (*frame).near_clip = FPlane { x: 0.0, y: 0.0, z: 0.0, w: 0.0 };
            (*frame).draw = [ptr::null_mut(); 3];
            (*frame).sprite = ptr::null_mut();
            let spans = scene_alloc::<FSpanBuffer, A>(s.context, allocator, s.stacks[2], |storage| {
                ok((s.span_construct)(s.context, storage))
            })?;
            (*frame).span = spans;
            span_edit(s.context, allocator, spans, empty_span(), |a, b| {
                span::alloc_index_for_screen(a, b, x, y, s.stacks[2])
            })?;
            ok((s.coords)(s.context, frame, &location, rotation))?;
            let origin = (*frame).coords.origin;
            let mut zone = 0;
            ok((s.zone)(s.context, viewport, &origin, &mut zone))?;
            (*frame).zone_number = zone;
            out.write(frame);
            Ok(())
        })();
        if result.is_ok() {
            cleanup.active = false;
        }
        result
    }
}
/// Ends one master scene and pops the master marks when the last scene closes.
///
/// # Safety
/// Must pair an earlier successful `master(s, ..)`; `s.scene_count` and `s.master_marks`
/// must still be live, and no frame from that scene may be used afterwards.
pub unsafe fn finish(s: &Hp2ScenePipelineHelperFrames) -> Result<(), RenderError> {
    let frames = MasterFrames {
        context: s.context,
        scene_count: s.scene_count,
        master_marks: s.master_marks,
        stacks: s.stacks,
        viewport: s.viewport,
        frame_construct: s.frame_construct,
        span_construct: s.span_construct,
        coords: s.coords,
        zone: s.zone,
        count_failure: s.count_failure,
    };
    unsafe { finish_with(&frames, &NativeStackOps(s)) }
}
/// Ends one master scene and pops the master marks when the last scene closes.
///
/// # Safety
/// Must pair an earlier successful `master_with` using the same `s` and `allocator`;
/// no frame from that scene may be used afterwards.
pub unsafe fn finish_with<A: SceneStackOps>(s: &MasterFrames, allocator: &A) -> Result<(), RenderError> {
    unsafe {
        *s.scene_count = (*s.scene_count).wrapping_sub(1);
        if *s.scene_count == 0 {
            for i in 0..3 {
                allocator.mark_pop(s.master_marks[i]);
            }
        }
        if *s.scene_count < 0 {
            ok((s.count_failure)(s.context))?;
        }
        Ok(())
    }
}
// Native Max(A,B) is A >= B ? A : B, including unordered floating values.
fn native_max(a: f32, b: f32) -> f32 {
    if a >= b { a } else { b }
}
unsafe fn bounds(frame: *mut FSceneNode, b: FScreenBounds, merging: bool) {
    unsafe {
        let xm = (b.min_x - (*frame).fx2) * -(*frame).r_proj.z;
        let xp = (b.max_x - (*frame).fx2) * (*frame).r_proj.z;
        let ym = (b.min_y - (*frame).fy2) * -(*frame).r_proj.z;
        let yp = (b.max_y - (*frame).fy2) * (*frame).r_proj.z;
        (*frame).prj_xm = if merging { native_max((*frame).prj_xm, xm) } else { xm };
        (*frame).prj_xp = if merging { native_max((*frame).prj_xp, xp) } else { xp };
        (*frame).prj_ym = if merging { native_max((*frame).prj_ym, ym) } else { ym };
        (*frame).prj_yp = if merging { native_max((*frame).prj_yp, yp) } else { yp };
    }
}
/// Placement lifetimes and scene sizing for the shared child-frame algorithm.
pub trait ChildFrameOps {
    /// Placement-constructs an `FSceneNode` in `storage`.
    ///
    /// # Safety
    /// `storage` must be unconstructed, aligned `FSceneNode` storage owned by the active
    /// scene stack and valid until its mark is popped.
    unsafe fn construct_frame(&self, storage: *mut c_void) -> Result<(), RenderError>;
    /// Placement-constructs an `FSpanBuffer` in `storage`.
    ///
    /// # Safety
    /// `storage` must be unconstructed, aligned `FSpanBuffer` storage owned by the active
    /// scene stack and valid until its mark is popped.
    unsafe fn construct_span(&self, storage: *mut c_void) -> Result<(), RenderError>;
    /// Computes the child frame's viewport size and projection.
    ///
    /// # Safety
    /// `frame` must be a live child frame in the current scene scope.
    unsafe fn size(&self, frame: *mut FSceneNode) -> Result<(), RenderError>;
}
struct NativeChildFrameOps<'a>(&'a Hp2ScenePipelineHelperFrames);
impl ChildFrameOps for NativeChildFrameOps<'_> {
    unsafe fn construct_frame(&self, storage: *mut c_void) -> Result<(), RenderError> {
        unsafe { ok((self.0.frame_construct)(self.0.context, storage)) }
    }
    unsafe fn construct_span(&self, storage: *mut c_void) -> Result<(), RenderError> {
        unsafe { ok((self.0.span_construct)(self.0.context, storage)) }
    }
    unsafe fn size(&self, frame: *mut FSceneNode) -> Result<(), RenderError> {
        unsafe { ok((self.0.size)(self.0.context, frame)) }
    }
}
/// Finds or creates a child (mirror/portal) frame through the native frame services.
///
/// # Safety
/// `parent` must be a live frame in the current scene, `spans` a live `FSpanBuffer`,
/// `screen` null or a valid `FScreenBounds`, `out` writable, and `s.stacks[2]` the active
/// scene stack.
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the native URender child-frame (mirror/portal) creation parameter list"
)]
pub unsafe fn child(
    s: &Hp2ScenePipelineHelperFrames,
    parent: *mut FSceneNode,
    spans: *const FSpanBuffer,
    level: *mut c_void,
    surf: i32,
    zone: i32,
    mirror: f32,
    near: FPlane,
    coords: FCoords,
    screen: *const FScreenBounds,
    out: *mut *mut FSceneNode,
) -> Result<(), RenderError> {
    unsafe {
        child_with(
            &NativeStackOps(s),
            &NativeChildFrameOps(s),
            s.context,
            s.stacks[2],
            parent,
            spans,
            level,
            surf,
            zone,
            mirror,
            near,
            coords,
            screen,
            out,
        )
    }
}
/// Finds or creates a child (mirror/portal) frame with typed allocator and frame operations.
///
/// # Safety
/// `parent` must be a live frame in the current scene, `spans` a live `FSpanBuffer`,
/// `screen` null or a valid `FScreenBounds`, `out` writable, and `stack` the active scene
/// stack that `allocator` and `context` serve.
#[expect(
    clippy::too_many_arguments,
    reason = "native child-frame parameter list plus the typed allocator, frame operations, context and stack"
)]
pub unsafe fn child_with<A: SceneStackOps, O: ChildFrameOps>(
    allocator: &A,
    ops: &O,
    context: *mut c_void,
    stack: *mut c_void,
    parent: *mut FSceneNode,
    spans: *const FSpanBuffer,
    level: *mut c_void,
    surf: i32,
    zone: i32,
    mirror: f32,
    near: FPlane,
    coords: FCoords,
    screen: *const FScreenBounds,
    out: *mut *mut FSceneNode,
) -> Result<(), RenderError> {
    unsafe {
        let mut frame = (*parent).child;
        while !frame.is_null() {
            if (*frame).level == level
                && (*frame).i_surf == surf
                && (*frame).parent == parent
                && (*frame).near_clip == near
                && (*frame).zone_number == zone
            {
                merge(context, allocator, (*frame).span, spans)?;
                if !screen.is_null() {
                    bounds(frame, screen.read(), true);
                }
                out.write(frame);
                return Ok(());
            }
            frame = (*frame).sibling;
        }
        frame =
            scene_alloc::<FSceneNode, A>(context, allocator, stack, |storage| ops.construct_frame(storage))?;
        ptr::copy_nonoverlapping(parent, frame, 1);
        let new_spans =
            scene_alloc::<FSpanBuffer, A>(context, allocator, stack, |storage| ops.construct_span(storage))?;
        (*frame).span = new_spans;
        (*frame).viewport = (*parent).viewport;
        (*frame).level = level;
        (*frame).i_surf = surf;
        (*frame).zone_number = zone;
        (*frame).recursion = (*parent).recursion.wrapping_add(1);
        (*frame).mirror = mirror;
        (*frame).near_clip = near;
        (*frame).coords = coords;
        (*frame).uncoords = coords_transpose(coords);
        (*frame).draw = [ptr::null_mut(); 3];
        (*frame).sprite = ptr::null_mut();
        (*frame).parent = parent;
        (*frame).child = ptr::null_mut();
        (*frame).sibling = (*parent).child;
        (*parent).child = frame;
        ops.size(frame)?;
        if !screen.is_null() {
            bounds(frame, screen.read(), false);
        }
        span_edit(context, allocator, new_spans, empty_span(), |a, b| span::alloc_index(a, b, 0, 0, stack))?;
        merge(context, allocator, new_spans, spans)?;
        out.write(frame);
        Ok(())
    }
}
/// Collects the BSP surfaces visible from `viewport` in the six axis directions.
///
/// # Safety
/// `viewport` must be live, `surfaces` must point to a live `TArray<INT>` that the
/// `add_surface` callback may grow, and every `s` callback, counter and stack must be live;
/// the viewport's rotation and fog are changed by this call.
pub unsafe fn visible(
    s: &Hp2ScenePipelineHelperFrames,
    viewport: *mut c_void,
    surfaces: *mut TArrayRaw,
) -> Result<(), RenderError> {
    unsafe {
        for (pitch, yaw) in [(0x4000, 0), (0xc000, 0), (0, 0), (0, 0x8000), (0, 0xc000), (0, 0x4000)] {
            let mut vector_mark = MaybeUninit::<FMemMark>::uninit();
            mem::mark_init(vector_mark.as_mut_ptr(), s.stacks[3].cast());
            ok((s.rotation)(s.context, viewport, pitch, yaw))?;
            let mut location = MaybeUninit::<FVector>::uninit();
            ok((s.location)(s.context, viewport, location.as_mut_ptr()))?;
            let rotation = [pitch, yaw, 0i32];
            let mut frame = ptr::null_mut();
            master(s, viewport, location.assume_init(), rotation.as_ptr().cast(), &mut frame)?;
            let mut fog = 0;
            ok((s.fog_get)(s.context, viewport, &mut fog))?;
            ok((s.fog_set)(s.context, viewport, 0))?;
            ok((s.occlude_bsp)(s.context, frame))?;
            for bin in 0..3 {
                let mut draw = (*frame).draw[bin];
                while !draw.is_null() {
                    let surf = (*draw).i_surf;
                    let mut found = false;
                    for i in 0..(*surfaces).array_num {
                        if *(*surfaces).data.cast::<i32>().add(i as usize) == surf {
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        ok((s.add_surface)(s.context, surfaces, surf))?;
                    }
                    draw = (*draw).next;
                }
            }
            ok((s.fog_set)(s.context, viewport, fog))?;
            finish(s)?;
            mem::mark_pop(vector_mark.assume_init_ref());
        }
        Ok(())
    }
}
/// Draws the world for one master frame through the native world services.
///
/// # Safety
/// `frame` must be a live master frame from `master`, and `s.editor`, `s.frame_stamp`,
/// `s.mover_rejects`, `s.ugly_flags`, `s.stacks` and the `s` callbacks must be live.
pub unsafe fn world(s: &Hp2ScenePipelineHelperFrames, frame: *mut FSceneNode) -> Result<(), RenderError> {
    let frames = WorldFrames {
        stacks: s.stacks,
        frame_stamp: s.frame_stamp,
        mover_rejects: s.mover_rejects,
        editor: unsafe { *s.editor != 0 },
        show_actors: s.show_actors,
        dyn_light: s.dyn_light,
    };
    unsafe { world_with(&frames, &NativeStackOps(s), &mut NativeWorldOps(s, false), frame) }
}
