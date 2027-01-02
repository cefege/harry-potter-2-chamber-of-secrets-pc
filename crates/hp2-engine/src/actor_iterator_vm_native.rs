//! Canonical actor foreach arguments and live world-query leaves.

use crate::actor_iterator::{self, Hp2ActorIteratorServices};
use hp2_abi::{
    FVector,
    engine::generated::{AActor, ULevel, UObject},
    render_span::FMemMark,
};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    script_call::{CallValue, IterationHost, NativeCall},
};
use std::{cell::RefCell, ffi::c_void, ptr};

struct Context<'a> {
    access: CoreAccess<'a>,
    error: RefCell<Option<RuntimeError>>,
}
impl Context<'_> {
    unsafe fn output<T>(&self, out: *mut T, value: RuntimeResult<T>) -> i32 {
        match value {
            Ok(value) => {
                unsafe {
                    out.write_unaligned(value);
                }
                0
            }
            Err(error) => {
                let mut first = self.error.borrow_mut();
                if first.is_none() {
                    *first = Some(error);
                }
                1
            }
        }
    }
    fn checked(&self, value: Result<(), i32>) -> RuntimeResult<()> {
        value.map_err(|_| {
            self.error
                .borrow_mut()
                .take()
                .unwrap_or_else(|| RuntimeError::new("Canonical actor iterator selection failed"))
        })
    }
}
unsafe fn context<'a>(raw: *mut c_void) -> &'a Context<'a> {
    unsafe { &*raw.cast() }
}
unsafe fn level(actor: *mut c_void) -> RuntimeResult<*mut ULevel> {
    if actor.is_null() {
        return Err(RuntimeError::new("Null canonical iterator receiver"));
    }
    let level = unsafe { ptr::addr_of!((*actor.cast::<AActor>()).x_level).read_unaligned().cast::<ULevel>() };
    if level.is_null() {
        return Err(RuntimeError::new("Canonical iterator receiver has no Level"));
    }
    Ok(level)
}
unsafe extern "C" fn count(raw: *mut c_void, actor: *mut c_void, out: *mut i32) -> i32 {
    unsafe { context(raw).output(out, level(actor).and_then(|level| crate::level_owner::actor_count(level))) }
}
unsafe extern "C" fn at(raw: *mut c_void, actor: *mut c_void, index: i32, out: *mut *mut c_void) -> i32 {
    let value = (|| unsafe {
        let level = level(actor)?;
        let count = crate::level_owner::actor_count(level)?;
        if index < 0 || index >= count {
            return Err(RuntimeError::new("Canonical iterator actor index is outside Level"));
        }
        Ok(crate::level_owner::actor_at(level, index).cast())
    })();
    unsafe { context(raw).output(out, value) }
}
unsafe extern "C" fn default_class(raw: *mut c_void, out: *mut *mut c_void) -> i32 {
    let context = unsafe { context(raw) };
    unsafe { context.output(out, context.access.native_class("Engine.Actor").map(|class| class.cast())) }
}
unsafe extern "C" fn is_a(raw: *mut c_void, actor: *mut c_void, class: *mut c_void, out: *mut i32) -> i32 {
    unsafe { context(raw).output(out, Ok(i32::from(hp2_core::object_model::is_a(actor, class)))) }
}
unsafe extern "C" fn hidden(raw: *mut c_void, actor: *mut c_void, out: *mut i32) -> i32 {
    unsafe { context(raw).output(out, Ok(i32::from((*actor.cast::<AActor>()).b_hidden()))) }
}
unsafe extern "C" fn fast_line(
    raw: *mut c_void,
    actor: *mut c_void,
    candidate: *mut c_void,
    trace: *const c_void,
    out: *mut i32,
) -> i32 {
    let value = (|| unsafe {
        let level = level(actor)?;
        let model = ptr::addr_of!((*level).model).read_unaligned().cast();
        let end = ptr::addr_of!((*candidate.cast::<AActor>()).location).read_unaligned();
        let start = trace.cast::<FVector>().read_unaligned();
        crate::collision_owner::model_fast_line_check(model, end, start).map(i32::from)
    })();
    unsafe { context(raw).output(out, value) }
}
unsafe extern "C" fn tag_none(raw: *mut c_void, tag: *const c_void, out: *mut i32) -> i32 {
    unsafe { context(raw).output(out, Ok(i32::from(tag.cast::<i32>().read_unaligned() == 0))) }
}
unsafe extern "C" fn tag_matches(
    raw: *mut c_void,
    actor: *mut c_void,
    tag: *const c_void,
    out: *mut i32,
) -> i32 {
    unsafe {
        let actual = ptr::addr_of!((*actor.cast::<AActor>()).tag).cast::<i32>().read_unaligned();
        context(raw).output(out, Ok(i32::from(actual == tag.cast::<i32>().read_unaligned())))
    }
}
unsafe extern "C" fn in_zone(raw: *mut c_void, actor: *mut c_void, zone: *mut c_void, out: *mut i32) -> i32 {
    unsafe { context(raw).output(out, Ok(i32::from(crate::actor::is_in_zone(actor.cast(), zone)))) }
}
fn services(context: &mut Context<'_>) -> Hp2ActorIteratorServices {
    Hp2ActorIteratorServices {
        context: (context as *mut Context<'_>).cast(),
        actor_count: count,
        actor_at: at,
        default_actor_class: default_class,
        actor_is_a: is_a,
        actor_is_hidden: hidden,
        actor_fast_line_check: fast_line,
        tag_is_none: tag_none,
        actor_tag_matches: tag_matches,
        actor_is_in_zone: in_zone,
    }
}

#[derive(Clone, Copy)]
enum Scan {
    Child,
    Based,
    Touching,
    Zone,
    Radius { radius: f32, location: FVector },
    Visible { radius: f32, location: FVector },
}

/// Live level-array scan for `ChildActors`, `BasedActors`, `TouchingActors`, `ZoneActors`,
/// `RadiusActors` and `VisibleActors`, yielding in the same order as the script iterators.
///
/// The interpreted `foreach` and compiled callers drive the identical cursor.
pub struct ActorCursor {
    requestor: std::ptr::NonNull<AActor>,
    base_class: *mut c_void,
    scan: Scan,
    cursor: i32,
}

impl ActorCursor {
    fn new(requestor: std::ptr::NonNull<AActor>, base_class: *mut c_void, scan: Scan) -> Self {
        Self { requestor, base_class, scan, cursor: 0 }
    }

    /// `ChildActors`: actors whose owner is `requestor`.
    pub fn child_actors(requestor: std::ptr::NonNull<AActor>, base_class: *mut c_void) -> Self {
        Self::new(requestor, base_class, Scan::Child)
    }

    /// `BasedActors`: actors based on `requestor`.
    pub fn based_actors(requestor: std::ptr::NonNull<AActor>, base_class: *mut c_void) -> Self {
        Self::new(requestor, base_class, Scan::Based)
    }

    /// `TouchingActors`: the non-null touching slots of `requestor`.
    pub fn touching_actors(requestor: std::ptr::NonNull<AActor>, base_class: *mut c_void) -> Self {
        Self::new(requestor, base_class, Scan::Touching)
    }

    /// `ZoneInfo.ZoneActors`: actors inside the `zone` actor.
    pub fn zone_actors(zone: std::ptr::NonNull<AActor>, base_class: *mut c_void) -> Self {
        Self::new(zone, base_class, Scan::Zone)
    }

    /// `RadiusActors`: actors within `radius` of `location`, widened by their collision radius.
    pub fn radius_actors(
        requestor: std::ptr::NonNull<AActor>,
        base_class: *mut c_void,
        radius: f32,
        location: FVector,
    ) -> Self {
        Self::new(requestor, base_class, Scan::Radius { radius, location })
    }

    /// `VisibleActors`: visible, non-hidden actors; a zero radius disables the range test.
    /// An omitted script location is the requestor's `Location`.
    pub fn visible_actors(
        requestor: std::ptr::NonNull<AActor>,
        base_class: *mut c_void,
        radius: f32,
        location: FVector,
    ) -> Self {
        Self::new(requestor, base_class, Scan::Visible { radius, location })
    }

    /// Writes the next selected actor, or null on exhaustion; returns whether one was selected.
    ///
    /// # Safety
    /// The requestor, class, their Core owner and the requestor's level must remain live across
    /// calls and callbacks. `out` must be writable throughout this call. The caller must root
    /// any objects needed across iterations; this cursor does not register GC roots.
    pub unsafe fn next(&mut self, access: CoreAccess<'_>, out: *mut *mut c_void) -> RuntimeResult<bool> {
        let mut context = Context { access, error: RefCell::new(None) };
        let services = services(&mut context);
        let object = self.requestor.as_ptr().cast::<c_void>();
        let mut index = -1;
        let selected = unsafe {
            match self.scan {
                Scan::Child => actor_iterator::child_actors_next(
                    object,
                    &raw mut self.base_class,
                    &raw mut self.cursor,
                    out,
                    &raw mut index,
                    &services,
                ),
                Scan::Based => actor_iterator::based_actors_next(
                    object,
                    &raw mut self.base_class,
                    &raw mut self.cursor,
                    out,
                    &raw mut index,
                    &services,
                ),
                Scan::Touching => actor_iterator::touching_actors_next(
                    object,
                    &raw mut self.base_class,
                    &raw mut self.cursor,
                    out,
                    &services,
                ),
                Scan::Zone => actor_iterator::zone_actors_next(
                    object,
                    &raw mut self.base_class,
                    &raw mut self.cursor,
                    out,
                    &services,
                ),
                Scan::Radius { radius, ref location } => actor_iterator::radius_actors_next(
                    object,
                    &raw mut self.base_class,
                    radius,
                    location,
                    &raw mut self.cursor,
                    out,
                    &raw mut index,
                    &services,
                ),
                Scan::Visible { radius, ref location } => actor_iterator::visible_actors_next(
                    object,
                    &raw mut self.base_class,
                    radius,
                    location,
                    &raw mut self.cursor,
                    out,
                    &raw mut index,
                    &services,
                ),
            }
        };
        context.checked(selected)?;
        Ok(!unsafe { out.read_unaligned() }.is_null())
    }
}

/// `TraceActors`: the hit chain of one `MultiLineCheck`, allocated from the `GMem` scratch stack.
///
/// Native `FMemMark` has no destructor: a caller pops with [`finish`](Self::finish) only after
/// the iteration ended normally; an error deliberately leaves the mark in place.
pub struct TraceActorsCursor {
    hit: *mut c_void,
    mark: FMemMark,
}

impl TraceActorsCursor {
    /// Runs the line check from `start` to `end` with `extent`, tracing actors.
    ///
    /// # Safety
    /// The requestor and its level must be live canonical objects owned by `access`.
    pub unsafe fn begin(
        access: CoreAccess<'_>,
        requestor: std::ptr::NonNull<AActor>,
        end: FVector,
        start: FVector,
        extent: FVector,
    ) -> RuntimeResult<Self> {
        unsafe {
            let level = level(requestor.as_ptr().cast())?;
            let level_info = ptr::addr_of!((*requestor.as_ptr()).level).read_unaligned().cast();
            let mark = access.scratch_memory().mark();
            let hit = crate::level_trace_owner::multi_line_check(
                access, level, level_info, end, start, extent, true, 0,
            )?
            .cast::<c_void>();
            Ok(Self { hit, mark })
        }
    }

    /// Writes the next hit's actor, location and normal (null actor on exhaustion); returns
    /// whether a hit was selected.
    ///
    /// # Safety
    /// The three outputs must be writable and the hit chain still allocated.
    pub unsafe fn next(
        &mut self,
        out_actor: *mut *mut c_void,
        out_location: *mut FVector,
        out_normal: *mut FVector,
    ) -> RuntimeResult<bool> {
        let has_hit = !self.hit.is_null();
        unsafe { actor_iterator::trace_actors_next(&raw mut self.hit, out_actor, out_location, out_normal) }
            .map_err(|_| RuntimeError::new("Canonical TraceActors selection failed"))?;
        Ok(has_hit)
    }

    /// Releases the scratch allocation after a normal end of iteration.
    ///
    /// # Safety
    /// No pointer into the hit chain may be dereferenced afterwards.
    pub unsafe fn finish(self, access: CoreAccess<'_>) {
        unsafe { access.scratch_memory().pop(&self.mark) }
    }
}

/// `VisibleCollidingActors`: the `ActorRadiusCheck` hash chain, allocated from `GMem`.
///
/// The same pop discipline as [`TraceActorsCursor`] applies.
pub struct VisibleCollidingCursor {
    link: *mut c_void,
    requestor: std::ptr::NonNull<AActor>,
    base_class: *mut c_void,
    ignore_hidden: i32,
    location: FVector,
    mark: FMemMark,
}

impl VisibleCollidingCursor {
    /// Collects the radius hash chain around `location`; a zero radius means 1000 units.
    ///
    /// # Safety
    /// The requestor, class and the requestor's level must be live objects owned by `access`.
    pub unsafe fn begin(
        access: CoreAccess<'_>,
        requestor: std::ptr::NonNull<AActor>,
        base_class: *mut c_void,
        mut radius: f32,
        location: FVector,
        ignore_hidden: bool,
    ) -> RuntimeResult<Self> {
        if radius == 0. {
            radius = 1000.;
        }
        unsafe {
            let level = level(requestor.as_ptr().cast())?;
            let mark = access.scratch_memory().mark();
            let link =
                crate::level_owner::hash_radius_check(access, level, location, radius)?.cast::<c_void>();
            Ok(Self { link, requestor, base_class, ignore_hidden: i32::from(ignore_hidden), location, mark })
        }
    }

    /// Writes the next visible actor, or null on exhaustion; returns whether one was selected.
    ///
    /// # Safety
    /// `out` must be writable throughout this call and the hash chain still allocated.
    pub unsafe fn next(&mut self, access: CoreAccess<'_>, out: *mut *mut c_void) -> RuntimeResult<bool> {
        let mut context = Context { access, error: RefCell::new(None) };
        let services = services(&mut context);
        unsafe {
            context.checked(actor_iterator::visible_colliding_actors_next(
                &raw mut self.link,
                self.requestor.as_ptr().cast(),
                &raw mut self.base_class,
                self.ignore_hidden,
                &self.location,
                out,
                &services,
            ))?;
            Ok(!out.read_unaligned().is_null())
        }
    }

    /// Releases the scratch allocation after a normal end of iteration.
    ///
    /// # Safety
    /// No pointer into the hash chain may be dereferenced afterwards.
    pub unsafe fn finish(self, access: CoreAccess<'_>) {
        unsafe { access.scratch_memory().pop(&self.mark) }
    }
}

/// Live `AllActors` scan with the same instrumentation as the script iterator.
pub struct AllActorsCursor {
    requestor: std::ptr::NonNull<AActor>,
    base_class: *mut c_void,
    tag: i32,
    cursor: i32,
    order: i32,
}

impl AllActorsCursor {
    /// Starts at the first level slot; a null class resolves to `Engine.Actor`.
    pub fn new(requestor: std::ptr::NonNull<AActor>, base_class: *mut c_void, tag: i32) -> Self {
        Self { requestor, base_class, tag, cursor: 0, order: 0 }
    }

    /// Writes the selected actor, or null on exhaustion, before notifying observers.
    ///
    /// # Safety
    /// The requestor, class, their Core owner and the requestor's level must remain
    /// live across calls and callbacks. `out` must be writable throughout this call,
    /// including reentrant callbacks. The caller must root any objects needed across
    /// callbacks or iterations; this cursor does not register GC roots.
    pub unsafe fn next(&mut self, access: CoreAccess<'_>, out: *mut *mut c_void) -> RuntimeResult<bool> {
        use crate::core_owner::{ActorAllActorsEvent, EngineState};
        let mut context = Context { access, error: RefCell::new(None) };
        let services = services(&mut context);
        let mut slot = -1;
        unsafe {
            context.checked(actor_iterator::all_actors_next(
                self.requestor.as_ptr().cast(),
                &raw mut self.base_class,
                (&raw const self.tag).cast(),
                &raw mut self.cursor,
                out,
                &raw mut slot,
                &services,
            ))?;
            let exhausted = out.read_unaligned().is_null();
            if !exhausted {
                let current_order = self.order;
                self.order = self.order.wrapping_add(1);
                hp2_core::ansi_trace_patrol::record_point_iterator_owned(
                    access,
                    self.requestor.as_ptr().cast(),
                    self.base_class.cast(),
                    self.tag,
                    slot,
                    out.read_unaligned().cast(),
                    current_order,
                )?;
            }
            let state = access
                .owner_context::<EngineState>()
                .ok_or_else(|| RuntimeError::new("AllActors has no canonical Engine owner"))?;
            let observer = state.actor_all_actors_observer.get();
            if let Some(observer) = observer {
                let requested_class = std::ptr::NonNull::new(self.base_class.cast())
                    .ok_or_else(|| RuntimeError::new("AllActors has no resolved requested class"))?;
                observer(
                    access,
                    ActorAllActorsEvent {
                        requestor: self.requestor,
                        requested_class,
                        tag: self.tag,
                        yielded: std::ptr::NonNull::new(out.read_unaligned().cast()),
                        slot,
                        exhausted,
                    },
                )?;
            }
            Ok(!exhausted)
        }
    }
}

/// The interpreted `foreach` loop host; a compiled caller has none and drives a cursor instead.
fn foreach_host<'call>(call: &NativeCall<'call>) -> RuntimeResult<IterationHost<'call>> {
    call.iteration_host().ok_or_else(|| RuntimeError::new("Actor iterator natives need a foreach caller"))
}

/// `iterator native function X(class<Actor> BaseClass, out Actor Actor, ...)`: the caller's
/// out lvalue is written at every step, so the call owner skips slot copyback.
fn out_actor(call: &NativeCall<'_>) -> RuntimeResult<*mut *mut c_void> {
    Ok(crate::engine_vm_native::out_address(call, 1)?.cast())
}

fn base_class(call: &NativeCall<'_>) -> RuntimeResult<*mut c_void> {
    Ok(call.object(CallValue::Argument(0), 0)?.cast())
}

unsafe fn scan_native(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
    scan: Scan,
) -> RuntimeResult<()> {
    let requestor = std::ptr::NonNull::new(object.cast::<AActor>())
        .ok_or_else(|| RuntimeError::new("Null canonical actor iterator receiver"))?;
    let base = base_class(call)?;
    let out = out_actor(call)?;
    let mut cursor = ActorCursor::new(
        requestor,
        base,
        match scan {
            Scan::Radius { .. } => Scan::Radius {
                radius: call.float(CallValue::Argument(2), 0)?,
                location: call.vector(CallValue::Argument(3), 0)?,
            },
            Scan::Visible { .. } => Scan::Visible {
                radius: call.float(CallValue::Argument(2), 0)?,
                location: call.vector(CallValue::Argument(3), 0)?,
            },
            other => other,
        },
    );
    let host = foreach_host(call)?;
    host(&mut || unsafe { cursor.next(access, out) })
}

unsafe fn child(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { scan_native(access, object, call, Scan::Child) }
}
unsafe fn based(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { scan_native(access, object, call, Scan::Based) }
}
unsafe fn touching(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { scan_native(access, object, call, Scan::Touching) }
}
unsafe fn zone(access: CoreAccess<'_>, object: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    unsafe { scan_native(access, object, call, Scan::Zone) }
}
unsafe fn radius(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let zero = FVector { x: 0., y: 0., z: 0. };
    unsafe { scan_native(access, object, call, Scan::Radius { radius: 0., location: zero }) }
}
unsafe fn visible(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let zero = FVector { x: 0., y: 0., z: 0. };
    unsafe { scan_native(access, object, call, Scan::Visible { radius: 0., location: zero }) }
}

/// `TraceActors(class BaseClass, out Actor, out vector HitLoc, out vector HitNorm, vector End,
/// optional vector Start, optional vector Extent)`.
///
/// `BaseClass` is evaluated by the source but does not filter hits. The scratch mark is popped
/// only when the loop ends normally.
unsafe fn trace_actors(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let requestor = std::ptr::NonNull::new(object.cast::<AActor>())
        .ok_or_else(|| RuntimeError::new("Null canonical TraceActors receiver"))?;
    let out = out_actor(call)?;
    let out_location = crate::engine_vm_native::out_address(call, 2)?.cast::<FVector>();
    let out_normal = crate::engine_vm_native::out_address(call, 3)?.cast::<FVector>();
    let end = call.vector(CallValue::Argument(4), 0)?;
    let start = call.vector(CallValue::Argument(5), 0)?;
    let extent = call.vector(CallValue::Argument(6), 0)?;
    unsafe {
        let mut cursor = TraceActorsCursor::begin(access, requestor, end, start, extent)?;
        let host = foreach_host(call)?;
        host(&mut || cursor.next(out, out_location, out_normal))?;
        cursor.finish(access);
    }
    Ok(())
}

/// `VisibleCollidingActors(class BaseClass, out Actor, optional float Radius, optional vector Loc,
/// optional bool bIgnoreHidden)`.
unsafe fn visible_colliding(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let requestor = std::ptr::NonNull::new(object.cast::<AActor>())
        .ok_or_else(|| RuntimeError::new("Null canonical VisibleCollidingActors receiver"))?;
    let base = base_class(call)?;
    let out = out_actor(call)?;
    let radius = call.float(CallValue::Argument(2), 0)?;
    let location = call.vector(CallValue::Argument(3), 0)?;
    let ignore_hidden = call.boolean(CallValue::Argument(4), 0)?;
    unsafe {
        let mut cursor =
            VisibleCollidingCursor::begin(access, requestor, base, radius, location, ignore_hidden)?;
        let host = foreach_host(call)?;
        host(&mut || cursor.next(access, out))?;
        cursor.finish(access);
    }
    Ok(())
}

unsafe fn all_actors(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let requestor = std::ptr::NonNull::new(object.cast::<AActor>())
        .ok_or_else(|| RuntimeError::new("Null canonical AllActors receiver"))?;
    let base = base_class(call)?;
    let out = out_actor(call)?;
    let tag = i32::from_ne_bytes(call.name(CallValue::Argument(2), 0)?);
    let mut cursor = AllActorsCursor::new(requestor, base, tag);
    let host = foreach_host(call)?;
    host(&mut || unsafe { cursor.next(access, out) })
}

/// An omitted `Loc` resolves to the receiver's `Location` after earlier arguments ran
/// (original `P_GET_VECTOR_OPTX(Loc, Location)`); other omitted optionals stay zero.
unsafe fn location_at_three(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    if argument == 3 {
        unsafe {
            slot.cast::<FVector>()
                .write_unaligned(ptr::addr_of!((*object.cast::<AActor>()).location).read_unaligned());
        }
    }
    Ok(())
}

/// `TraceActors`' omitted `Start` is the receiver's `Location`, read at the omission point.
unsafe fn location_at_five(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    if argument == 5 {
        unsafe {
            slot.cast::<FVector>()
                .write_unaligned(ptr::addr_of!((*object.cast::<AActor>()).location).read_unaligned());
        }
    }
    Ok(())
}

pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 9] = [
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "ChildActors",
        native_index: Some(305),
        handler: child,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "BasedActors",
        native_index: Some(306),
        handler: based,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "TouchingActors",
        native_index: Some(307),
        handler: touching,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ZoneInfo",
        function_name: "ZoneActors",
        native_index: Some(308),
        handler: zone,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "RadiusActors",
        native_index: Some(310),
        handler: radius,
        default_for: Some(location_at_three),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "VisibleActors",
        native_index: Some(311),
        handler: visible,
        default_for: Some(location_at_three),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "TraceActors",
        native_index: Some(309),
        handler: trace_actors,
        default_for: Some(location_at_five),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "VisibleCollidingActors",
        native_index: Some(312),
        handler: visible_colliding,
        default_for: Some(location_at_three),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "AllActors",
        native_index: Some(304),
        handler: all_actors,
        default_for: None,
    },
];
