//! Scene draw: the per-frame draw walk over BSP surfaces, dynamics and Lumos.

use super::{Hp2SceneStackServices, push_stack};
use crate::RenderError;
use crate::particle::madd;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use core::{ffi::c_void, ptr};
use hp2_abi::FVector;
use hp2_abi::render_scene::*;
use hp2_core::math::{plane_dot, vector_add, vector_scale, vector_sub, vector_transform_point};

#[inline]
fn madd64(a: f64, b: f64, c: f64) -> f64 {
    #[cfg(target_arch = "aarch64")]
    {
        a.mul_add(b, c)
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        a * b + c
    }
}

#[repr(C)]
pub struct Hp2ScenePipelineDrawPacket {
    pub p: [*mut c_void; 12],
    pub n: [i32; 12],
    pub f: [f32; 16],
    pub d: [f64; 2],
}
impl Default for Hp2ScenePipelineDrawPacket {
    fn default() -> Self {
        unsafe { core::mem::zeroed() }
    }
}
#[repr(C)]
pub struct Hp2ScenePipelineDrawServices {
    pub context: *mut c_void,
    pub memory: Hp2SceneStackServices,
    pub stack: *mut c_void,
    pub call: unsafe extern "C" fn(*mut c_void, u32, *mut FSceneNode, *mut Hp2ScenePipelineDrawPacket) -> i32,
}
/// Typed allocator and leaf host for the shared complete scene draw policy.
/// Native FFI remains an adapter; canonical Core can implement this without
/// calling Engine/Core object methods.
pub trait DrawOps {
    /// Allocates pointer-aligned draw scratch memory.
    ///
    /// # Safety
    /// The draw stack behind this implementation must be live with the caller's mark held; the
    /// returned `bytes` bytes are uninitialized and valid until that mark is popped.
    unsafe fn push(&self, bytes: usize) -> core::result::Result<*mut u8, RenderError>;
    /// Runs one draw leaf operation.
    ///
    /// # Safety
    /// `frame` must be the live frame being drawn, and `packet` must carry the pointers and
    /// values that `op` reads, all live for the call.
    unsafe fn call(
        &self,
        op: DrawOperation,
        frame: *mut FSceneNode,
        packet: &mut Hp2ScenePipelineDrawPacket,
    ) -> core::result::Result<(), RenderError>;
}
struct NativeDrawOps<'a>(&'a Hp2ScenePipelineDrawServices);
impl DrawOps for NativeDrawOps<'_> {
    unsafe fn push(&self, bytes: usize) -> Result<*mut u8> {
        unsafe {
            push_stack(
                &self.0.memory,
                self.0.context,
                self.0.stack,
                bytes as i32,
                core::mem::align_of::<*mut c_void>() as i32,
                0,
            )
            .map_err(|_| RenderError)
        }
    }
    unsafe fn call(
        &self,
        op: DrawOperation,
        frame: *mut FSceneNode,
        packet: &mut Hp2ScenePipelineDrawPacket,
    ) -> Result {
        if unsafe { (self.0.call)(self.0.context, op as u32, frame, packet) } == 0 {
            Err(RenderError)
        } else {
            Ok(())
        }
    }
}
unsafe fn allocate(s: &dyn DrawOps, bytes: i32) -> Result<*mut u8> {
    unsafe { s.push(bytes as usize) }
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Corona {
    actor: *mut c_void,
    index: i32,
    bright: f32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct SpriteKey {
    sprite: *mut FDynamicSprite,
    /// `UObject::Index` of the actor's class. UE1 keyed this sort on the `UClass*`
    /// address, which made the draw order (and the render-path `appFrand` draws of
    /// particle systems) depend on heap layout; the object index groups by class the
    /// same way and is identical across runs.
    class: i32,
}
#[repr(C)]
struct Hp2ScenePipelineDrawDecal {
    vertices: [FVector; 4],
    actor: *mut c_void,
    nodes: TArrayRaw,
}
const _: () = assert!(core::mem::size_of::<Hp2ScenePipelineDrawDecal>() == 72);
unsafe fn decal_at(surf: *mut FBspSurf, i: usize) -> *mut Hp2ScenePipelineDrawDecal {
    unsafe { (*surf).decals.data.cast::<Hp2ScenePipelineDrawDecal>().add(i) }
}
type Result<T = ()> = core::result::Result<T, RenderError>;
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DrawOperation {
    Frame = 0,
    Clear = 2,
    Actor = 3,
    DrawSprite = 4,
    Surface = 6,
    GetTexture = 7,
    Texture = 8,
    Lock = 9,
    Unlock = 10,
    Light = 11,
    Transform = 12,
    Flat = 13,
    HitPush = 14,
    HitPop = 15,
    Complex = 16,
    LightFinish = 17,
    Clip = 19,
    Triangles = 20,
    DecalTime = 21,
    CacheGet = 22,
    CacheCreate = 23,
    CacheUnlock = 24,
    Now = 25,
    Trace = 26,
    ActorIndex = 27,
    CoronaSources = 28,
    LevelActor = 29,
    Icon = 30,
    Sky = 31,
    Finish = 32,
    Distance = 33,
    Lumos = 34,
    Debug = 35,
    Log = 36,
    Flare = 37,
    Valid = 38,
    GetDefaultTexture = 39,
    WorldTextureLod = 40,
    DecalTimeEnd = 41,
}
const FRAME: DrawOperation = DrawOperation::Frame;
const CLEAR: DrawOperation = DrawOperation::Clear;
const ACTOR: DrawOperation = DrawOperation::Actor;
const DRAW_SPRITE: DrawOperation = DrawOperation::DrawSprite;
const SURFACE: DrawOperation = DrawOperation::Surface;
const GET_TEXTURE: DrawOperation = DrawOperation::GetTexture;
const TEXTURE: DrawOperation = DrawOperation::Texture;
const LOCK: DrawOperation = DrawOperation::Lock;
const UNLOCK: DrawOperation = DrawOperation::Unlock;
const LIGHT: DrawOperation = DrawOperation::Light;
const TRANSFORM: DrawOperation = DrawOperation::Transform;
const FLAT: DrawOperation = DrawOperation::Flat;
const HIT_PUSH: DrawOperation = DrawOperation::HitPush;
const HIT_POP: DrawOperation = DrawOperation::HitPop;
const COMPLEX: DrawOperation = DrawOperation::Complex;
const LIGHT_FINISH: DrawOperation = DrawOperation::LightFinish;
const CLIP: DrawOperation = DrawOperation::Clip;
const TRIANGLES: DrawOperation = DrawOperation::Triangles;
const DECAL_TIME: DrawOperation = DrawOperation::DecalTime;
const DECAL_TIME_END: DrawOperation = DrawOperation::DecalTimeEnd;
const CACHE_GET: DrawOperation = DrawOperation::CacheGet;
const CACHE_CREATE: DrawOperation = DrawOperation::CacheCreate;
const CACHE_UNLOCK: DrawOperation = DrawOperation::CacheUnlock;
const NOW: DrawOperation = DrawOperation::Now;
const TRACE: DrawOperation = DrawOperation::Trace;
const ACTOR_INDEX: DrawOperation = DrawOperation::ActorIndex;
const CORONA_SOURCES: DrawOperation = DrawOperation::CoronaSources;
const LEVEL_ACTOR: DrawOperation = DrawOperation::LevelActor;
const ICON: DrawOperation = DrawOperation::Icon;
const SKY: DrawOperation = DrawOperation::Sky;
const FINISH: DrawOperation = DrawOperation::Finish;
const DISTANCE: DrawOperation = DrawOperation::Distance;
const LUMOS: DrawOperation = DrawOperation::Lumos;
const DEBUG: DrawOperation = DrawOperation::Debug;
const LOG: DrawOperation = DrawOperation::Log;
const FLARE: DrawOperation = DrawOperation::Flare;
const VALID: DrawOperation = DrawOperation::Valid;
unsafe fn call(
    s: &dyn DrawOps,
    frame: *mut FSceneNode,
    op: DrawOperation,
    p: &[*mut c_void],
    n: &[i32],
    f: &[f32],
) -> Result<Hp2ScenePipelineDrawPacket> {
    let mut q = Hp2ScenePipelineDrawPacket::default();
    q.p[..p.len()].copy_from_slice(p);
    q.n[..n.len()].copy_from_slice(n);
    q.f[..f.len()].copy_from_slice(f);
    unsafe { s.call(op, frame, &mut q) }?;
    Ok(q)
}
// An unactivated appearing surface must not draw. A zero-contribution
// blend is not guaranteed when its texture contains non-opaque alpha.
fn pending_lumos_appear(flags: u32) -> bool {
    flags & super::LUMOS == super::LUMOS && flags & 0x00200000 != 0 && flags & super::LUMOS_ON == 0
}
unsafe fn lumos_player(
    s: &dyn DrawOps,
    frame: *mut FSceneNode,
) -> Result<Option<Hp2ScenePipelineDrawPacket>> {
    let player = unsafe { call(s, frame, LUMOS, &[], &[0, 0, 0, 0, 0, 1], &[]) }?;
    if player.n[3] == 0 {
        return Ok(None);
    }
    let state = unsafe { call(s, frame, LUMOS, &[], &[0, 0, 0, player.n[3], 0, 2], &[]) }?;
    Ok(Some(state))
}
fn vec(f: &[f32]) -> FVector {
    FVector { x: f[0], y: f[1], z: f[2] }
}
// Match UnTemplate::Sort, including exchanges of equal keys. Rust's sort
// intentionally has different equal-key ordering and must not replace this.
unsafe fn sort<T: Copy>(a: *mut T, len: usize, mut cmp: impl FnMut(T, T) -> i32) {
    if len < 2 {
        return;
    }
    let mut stack = [(0usize, 0usize); 32];
    let mut count = 1;
    stack[0] = (0, len - 1);
    while count != 0 {
        count -= 1;
        let (mut lo, mut hi) = stack[count];
        loop {
            let n = hi - lo + 1;
            if n <= 8 {
                while hi > lo {
                    let mut max = lo;
                    for i in lo + 1..=hi {
                        if cmp(unsafe { *a.add(i) }, unsafe { *a.add(max) }) > 0 {
                            max = i
                        }
                    }
                    unsafe { ptr::swap(a.add(max), a.add(hi)) };
                    hi -= 1;
                }
                break;
            }
            unsafe { ptr::swap(a.add(lo + n / 2), a.add(lo)) };
            let (mut l, mut r) = (lo, hi + 1);
            loop {
                l += 1;
                while l <= hi && cmp(unsafe { *a.add(l) }, unsafe { *a.add(lo) }) <= 0 {
                    l += 1
                }
                r -= 1;
                while r > lo && cmp(unsafe { *a.add(r) }, unsafe { *a.add(lo) }) >= 0 {
                    r -= 1
                }
                if l > r {
                    break;
                }
                unsafe { ptr::swap(a.add(l), a.add(r)) };
            }
            unsafe { ptr::swap(a.add(lo), a.add(r)) };
            if (r as isize - 1 - lo as isize) >= (hi as isize - l as isize) {
                if lo + 1 < r {
                    stack[count] = (lo, r - 1);
                    count += 1
                }
                if hi > l {
                    lo = l;
                    continue;
                }
            } else {
                if hi > l {
                    stack[count] = (l, hi);
                    count += 1
                }
                if lo + 1 < r {
                    hi = r - 1;
                    continue;
                }
            }
            break;
        }
    }
}
unsafe fn actor(s: &dyn DrawOps, f: *mut FSceneNode, a: *mut c_void) -> Result<Hp2ScenePipelineDrawPacket> {
    unsafe { call(s, f, ACTOR, &[a], &[], &[]) }
}
unsafe fn texture(s: &dyn DrawOps, f: *mut FSceneNode, t: *mut c_void) -> Result<*mut c_void> {
    Ok(unsafe {
        call(s, f, if t.is_null() { DrawOperation::GetDefaultTexture } else { GET_TEXTURE }, &[t], &[], &[])
    }?
    .p[0])
}
unsafe fn add_corona(
    s: &dyn DrawOps,
    f: *mut FSceneNode,
    c: *mut Corona,
    free: &mut usize,
    a: *mut c_void,
    delta: f32,
) -> Result {
    let v = unsafe { actor(s, f, a) }?;
    if v.n[3] == 0 || v.p[2].is_null() || v.n[4] != 0 {
        return Ok(());
    }
    if unsafe { call(s, f, TRACE, &[a], &[], &[]) }?.n[0] == 0 {
        return Ok(());
    }
    for i in 0..32 {
        if unsafe { (*c.add(i)).actor } == a {
            let bright = madd(2.0, delta, unsafe { (*c.add(i)).bright });
            unsafe { (*c.add(i)).bright = if 1.0 < bright { 1.0 } else { bright } };
            return Ok(());
        }
    }
    while *free < 32 && !unsafe { (*c.add(*free)).actor }.is_null() {
        *free += 1
    }
    if *free < 32 {
        // Preserve publication before the SDK actor-index lookup.
        unsafe { (*c.add(*free)).actor = a };
        let index = unsafe { call(s, f, ACTOR_INDEX, &[a], &[], &[]) }?.n[0];
        unsafe {
            (*c.add(*free)).index = index;
            (*c.add(*free)).bright = if 1.0 < 2.0 * delta { 1.0 } else { 2.0 * delta }
        };
    }
    Ok(())
}
static TIME_READY: AtomicBool = AtomicBool::new(false);
static LAST_TIME: AtomicU64 = AtomicU64::new(0);
unsafe fn coronas(s: &dyn DrawOps, f: *mut FSceneNode) -> Result {
    let info = unsafe { call(s, f, FRAME, &[], &[], &[]) }?;
    if info.n[4] == -1 || info.p[4].is_null() || info.n[5] == 0 || unsafe { (*f).recursion } != 0 {
        return Ok(());
    }
    let mut cache = unsafe { call(s, f, CACHE_GET, &[], &[], &[]) }?;
    if cache.p[0].is_null() {
        cache = unsafe { call(s, f, CACHE_CREATE, &[], &[], &[]) }?;
        for i in 0..32 {
            unsafe { (*cache.p[0].cast::<Corona>().add(i)).actor = ptr::null_mut() }
        }
    }
    let c = cache.p[0].cast::<Corona>();
    if !TIME_READY.load(Ordering::Relaxed) {
        LAST_TIME.store(unsafe { call(s, f, NOW, &[], &[], &[]) }?.d[0].to_bits(), Ordering::Relaxed);
        TIME_READY.store(true, Ordering::Relaxed);
    }
    let now = unsafe { call(s, f, NOW, &[], &[], &[]) }?.d[0].to_bits() as i64;
    let delta = 3.0 * (now.wrapping_sub(LAST_TIME.load(Ordering::Relaxed) as i64) as f32 / 4294967296.0_f32);
    LAST_TIME.store(unsafe { call(s, f, NOW, &[], &[], &[]) }?.d[0].to_bits(), Ordering::Relaxed);
    for i in 0..32 {
        unsafe {
            if !(*c.add(i)).actor.is_null() {
                (*c.add(i)).bright -= delta;
                if (*c.add(i)).bright < 0.0 {
                    (*c.add(i)).actor = ptr::null_mut()
                }
            }
        }
    }
    let mut free = 0;
    let sources = unsafe { call(s, f, CORONA_SOURCES, &[], &[], &[]) }?;
    if sources.n[0] != -1 {
        let mut i = sources.n[0];
        let lights = sources.p[0].cast::<TArrayRaw>();
        loop {
            // The TArray header belongs to the model; reacquire its data
            // after each add_corona callback, never retain an element borrow.
            let light = unsafe { *(*lights).data.cast::<*mut c_void>().add(i as usize) };
            if light.is_null() {
                break;
            }
            unsafe { add_corona(s, f, c, &mut free, light, delta) }?;
            i += 1;
        }
    }
    let mut link = sources.p[1].cast::<FVolActorLink>();
    while !link.is_null() {
        let a = unsafe { (*link).actor };
        unsafe { add_corona(s, f, c, &mut free, a, delta) }?;
        link = unsafe { (*link).next }
    }
    for i in 0..32 {
        // Empty cache slots initialize only actor, not index or brightness.
        if unsafe { (*c.add(i)).actor }.is_null() {
            continue;
        }
        let entry = unsafe { *c.add(i) };
        let count = unsafe { call(s, f, LEVEL_ACTOR, &[], &[-1], &[]) }?.n[0];
        if entry.index > count {
            continue;
        }
        if unsafe { call(s, f, LEVEL_ACTOR, &[], &[entry.index, 1], &[]) }?.p[0] != entry.actor {
            continue;
        }
        unsafe { call(s, f, VALID, &[entry.actor], &[], &[]) }?;
        let light = unsafe { actor(s, f, entry.actor) }?;
        let loc = vector_transform_point(vec(&light.f), unsafe { (*f).coords });
        if loc.z.partial_cmp(&1.0) != Some(core::cmp::Ordering::Greater) {
            continue;
        }
        let h = light.n[5] as f32;
        let hue = if h < 86.0 {
            [(85.0 - h) / 85.0, h / 85.0, 0.0]
        } else if h < 171.0 {
            [0.0, (170.0 - h) / 85.0, (h - 85.0) / 85.0]
        } else {
            [(h - 170.0) / 85.0, 0.0, (255.0 - h) / 84.0]
        };
        let alpha = light.n[6] as f32 / 255.0;
        let rz = unsafe { (*f).proj.z } / loc.z;
        let x = madd(loc.x, rz, unsafe { (*f).fx2 });
        let y = madd(loc.y, rz, unsafe { (*f).fy2 });
        let scale = 512.0 * light.f[4] * unsafe { (*f).x } as f32 / 640.0;
        let legend = info.n[8] != 0;
        // Native FVector operators call the existing Rust ABI separately;
        // preserve those rounded vector operations rather than fusing them.
        let hue = vec(&hue);
        let color = vector_add(hue, vector_scale(vector_sub(FVector { x: 1.0, y: 1.0, z: 1.0 }, hue), alpha));
        if legend && light.n[7] != 0 {
            let mut j = 0;
            loop {
                let count = unsafe { call(s, f, FLARE, &[entry.actor], &[], &[]) }?.n[0];
                if j >= count {
                    break;
                }
                let q = unsafe { call(s, f, FLARE, &[entry.actor], &[j, 1], &[]) }?;
                if q.p[0].is_null() {
                    break;
                }
                let xx = madd((q.f[2] as i32 / 2) as f32 - x, -q.f[0], x);
                let yy = madd((q.f[3] as i32 / 2) as f32 - y, -q.f[0], y);
                let ax = scale / 2.0;
                let ay = (scale - ((unsafe { (*f).x } - unsafe { (*f).y }) / 2) as f32) / 2.0;
                if j == 0 && (xx < ax || yy < ay || xx > q.f[4] - ax || yy > q.f[5] - ay) {
                    break;
                }
                let sc = (scale as f64 * 0.2 * q.f[1] as f64) as f32;
                let brightness = unsafe { (*c.add(i)).bright } * rz;
                let tint = vector_scale(color, brightness);
                unsafe {
                    call(
                        s,
                        f,
                        ICON,
                        &[q.p[0]],
                        &[],
                        &[madd(-0.5, sc, xx), madd(-0.5, sc, yy), sc, tint.x, tint.y, tint.z],
                    )
                }?;
                j += 1;
            }
        }
        let skin = if legend { unsafe { actor(s, f, entry.actor) }?.p[2] } else { light.p[2] };
        let brightness =
            if legend { (unsafe { (*c.add(i)).bright }) * rz } else { unsafe { (*c.add(i)).bright } };
        let tint = vector_scale(color, brightness);
        unsafe {
            call(
                s,
                f,
                ICON,
                &[skin],
                &[],
                &[madd(-0.5, scale, x), madd(-0.5, scale, y), scale, tint.x, tint.y, tint.z],
            )
        }?;
    }
    unsafe { call(s, f, CACHE_UNLOCK, &[cache.p[1]], &[], &[]) }?;
    Ok(())
}
unsafe fn surface(s: &dyn DrawOps, f: *mut FSceneNode, draw: *mut FBspDrawList, pass: i32) -> Result {
    let q = unsafe { call(s, f, SURFACE, &[draw.cast()], &[], &[]) }?;
    let surf = q.p[0].cast::<FBspSurf>();
    let si = q.p[1].cast::<FSurfaceInfo>();
    let facet = q.p[2].cast::<FSurfaceFacet>();
    let flags = unsafe { (*surf).poly_flags };
    let t = unsafe { texture(s, f, (*surf).texture) }?;
    let mut u = unsafe { (*surf).pan_u } as f32;
    let mut v = unsafe { (*surf).pan_v } as f32;
    if flags & 0x200 != 0 {
        u += ((q.f[0] * 35.0 * q.f[1] * 256.0) as i32 & 0x3ffff) as f32 / 256.0
    }
    if flags & 0x400 != 0 {
        v += ((q.f[0] * 35.0 * q.f[2] * 256.0) as i32 & 0x3ffff) as f32 / 256.0
    }
    if flags & 0x2000 != 0 {
        let time = q.f[0];
        let sin = hp2_core::ansi_math::sin;
        let cos = hp2_core::ansi_math::cos;
        u = (u as f64 + madd64(8.0, sin(time as f64), 4.0 * cos((2.3 * time) as f64))) as f32;
        v = (v as f64 + madd64(8.0, cos(time as f64), 4.0 * sin((2.3 * time) as f64))) as f32;
    }
    unsafe { call(s, f, LOCK, &[t], &[0], &[-u, -v]) }?;
    let tv = unsafe { call(s, f, TEXTURE, &[t], &[], &[]) }?;
    if !tv.p[0].is_null()
        && unsafe { (*si).poly_flags } & 0x04000000 == 0
        && !tv.p[2].is_null()
        && unsafe { call(s, f, DrawOperation::WorldTextureLod, &[tv.p[2]], &[], &[]) }?.n[0] == 0
    {
        unsafe { call(s, f, LOCK, &[tv.p[0]], &[1], &[]) }?;
    }
    let tv = unsafe { call(s, f, TEXTURE, &[t], &[], &[]) }?;
    if !tv.p[1].is_null() {
        unsafe { call(s, f, LOCK, &[tv.p[1]], &[2], &[]) }?;
    }
    let fi = unsafe { call(s, f, FRAME, &[], &[], &[]) }?;
    if unsafe { (*surf).i_light_map } != -1 && fi.n[1] == 5 && fi.n[2] != 0 && fi.n[3] == 0 {
        unsafe { call(s, f, LIGHT, &[draw.cast()], &[(pass == 0) as i32], &[]) }?;
    }
    unsafe { call(s, f, TRANSFORM, &[], &[], &[]) }?;
    if fi.n[1] == 2 || fi.n[1] == 3 || fi.n[1] == 4 {
        let fq = unsafe { call(s, f, FLAT, &[draw.cast()], &[0], &[]) }?;
        let ft = unsafe { texture(s, f, fq.p[0]) }?;
        let fq = unsafe { call(s, f, FLAT, &[ft], &[1], &[]) }?;
        let mut color = [0.0; 3];
        if fi.n[1] == 3 {
            let i = fq.n[0];
            color = [
                (i.wrapping_mul(67) & 255) as f32 / 256.0,
                (i.wrapping_mul(1371) & 255) as f32 / 256.0,
                (i.wrapping_mul(1991) & 255) as f32 / 256.0,
            ]
        } else if fi.n[1] == 4 {
            let h = unsafe { (*draw).i_node } / 32;
            let hsv = unsafe { call(s, f, FLAT, &[], &[2, h], &[]) }?;
            color.copy_from_slice(&hsv.f[..3]);
        } else {
            let zone = unsafe { (*draw).i_zone };
            if zone == 0 {
                color.copy_from_slice(&fq.f[..3])
            } else {
                color = [
                    ((zone * 67) & 255) as f32 / 256.0,
                    ((zone * 1371) & 255) as f32 / 256.0,
                    ((zone * 1991) & 255) as f32 / 256.0,
                ]
            };
            for c in &mut color {
                *c *= 0.5 + (unsafe { (*draw).i_node } & 7) as f32 / 16.0
            }
        }
        unsafe { call(s, f, FLAT, &[], &[3], &color) }?;
        unsafe { (*si).poly_flags |= 0x40000000 };
    }
    unsafe { call(s, f, HIT_PUSH, &[draw.cast()], &[], &[]) }?;
    let lumos = unsafe { call(s, f, LUMOS, &[draw.cast()], &[], &[]) }?;
    let lf = lumos.n[0] as u32;
    if lumos.n[1] != 0 && lf & 0x00800040 != 0 && lumos.n[2] == 0 {
        if let Some(lumos) = unsafe { lumos_player(s, f) }? {
            let mut lf = lf;
            let mut alpha = if lf & 0x00200000 != 0 { 255 } else { 0 };
            let mut render = true;
            if fi.n[0] != 0 {
                if lf & 0x40000 != 0 {
                    lf |= 4
                } else if lumos.n[4] == 0 && lf & 0x00200000 != 0 {
                    render = false
                }
                lf &= !(0x00800040 | 0x00200000 | 0x40000);
            } else if pending_lumos_appear(lf) {
                render = false;
            } else if lf & 0x40000 != 0 {
                let poly = unsafe { (*facet).polys };
                if poly.is_null() {
                    render = false
                } else {
                    let mut distance = 99999.0;
                    for i in 0..unsafe { (*poly).num_pts } as usize {
                        let point = unsafe { *(*poly).pts.as_ptr().add(i) };
                        let d = unsafe { call(s, f, DISTANCE, &[point.cast()], &[], &[]) }?.f[0];
                        if d < distance {
                            distance = d
                        }
                    }
                    let radius = lumos.f[0] * 0.8;
                    let ratio = distance / radius;
                    let min = hp2_core::math::positive_min(1.0, ratio);
                    lf &= !0x80000000;
                    if lf & 0x00200000 != 0 {
                        alpha = (255.0 * min) as i32;
                        if alpha < 100 {
                            alpha = 100
                        }
                    } else {
                        alpha = madd(-255.0, min, 255.0) as i32;
                        if alpha > 200 {
                            alpha = 200
                        } else if alpha == 0 {
                            lf |= 0x80000000
                        }
                    }
                }
            } else if lf & 0x00200000 == 0 {
                lf |= 0x80000000
            }
            if render {
                if unsafe { call(s, f, DEBUG, &[], &[], &[]) }?.n[0] != 0 && alpha < 255 {
                    let counter = unsafe { call(s, f, DEBUG, &[], &[1], &[]) }?.n[1];
                    if counter < 64 || counter.wrapping_add(1) % 512 == 0 {
                        unsafe { call(s, f, LOG, &[draw.cast()], &[lf as i32, alpha], &[]) }?;
                    }
                }
                unsafe { call(s, f, COMPLEX, &[], &[lf as i32, alpha], &[]) }?;
            }
        }
    } else {
        unsafe { call(s, f, COMPLEX, &[], &[(*si).poly_flags as i32, 255], &[]) }?;
    }
    unsafe { call(s, f, HIT_POP, &[], &[], &[]) }?;
    if fi.n[9] != 0 {
        unsafe { call(s, f, DECAL_TIME, &[], &[], &[]) }?;
        if fi.n[0] == 0 && fi.n[6] != 0 && flags & 0x08000000 == 0 {
            let mut i = 0usize;
            let mut locked = false;
            let mut dt = ptr::null_mut();
            while i < unsafe { (*surf).decals.array_num } as usize {
                if !locked {
                    let a = unsafe { (*decal_at(surf, i)).actor };
                    let a = unsafe { actor(s, f, a) }?;
                    dt = unsafe { texture(s, f, a.p[1]) }?;
                    unsafe { call(s, f, LOCK, &[dt], &[3], &[]) }?;
                }
                let mut poly = unsafe { (*facet).polys };
                while !poly.is_null() {
                    // No array reference or iterator survives an SDK callback.
                    let d = unsafe { decal_at(surf, i) };
                    let nodes = unsafe { (*d).nodes };
                    let mut found = nodes.array_num == 0;
                    for j in 0..nodes.array_num as usize {
                        if unsafe { *nodes.data.cast::<i32>().add(j) } == unsafe { (*poly).i_node } {
                            found = true;
                            break;
                        }
                    }
                    if found {
                        let clipped =
                            unsafe { call(s, f, CLIP, &[surf.cast(), d.cast(), poly.cast()], &[], &[]) }?;
                        if clipped.n[0] != 0 {
                            let a = unsafe { (*decal_at(surf, i)).actor };
                            let style = unsafe { actor(s, f, a) }?.n[0];
                            let pf = if style == 4 {
                                0x40000040
                            } else if style == 3 {
                                4
                            } else {
                                0
                            };
                            unsafe {
                                call(
                                    s,
                                    f,
                                    TRIANGLES,
                                    &[a, clipped.p[0], draw.cast()],
                                    &[clipped.n[0], pf],
                                    &[],
                                )
                            }?;
                        }
                    }
                    poly = unsafe { (*poly).next };
                }
                let same = if i + 1 < unsafe { (*surf).decals.array_num } as usize {
                    let a = unsafe { (*decal_at(surf, i)).actor };
                    let texture = unsafe { actor(s, f, a) }?.p[1];
                    let b = unsafe { (*decal_at(surf, i + 1)).actor };
                    unsafe { actor(s, f, b) }?.p[1] == texture
                } else {
                    false
                };
                if same {
                    locked = true
                } else if !dt.is_null() {
                    unsafe { call(s, f, UNLOCK, &[dt], &[3], &[]) }?;
                    locked = false
                }
                i += 1;
            }
        }
        unsafe { call(s, f, DECAL_TIME_END, &[], &[], &[]) }?;
    }
    unsafe { call(s, f, UNLOCK, &[t], &[0], &[]) }?;
    if !unsafe { (*si).detail_texture }.is_null() {
        let tv = unsafe { call(s, f, TEXTURE, &[t], &[], &[]) }?;
        unsafe { call(s, f, UNLOCK, &[tv.p[0]], &[1], &[]) }?;
    }
    if !unsafe { (*si).macro_texture }.is_null() {
        let tv = unsafe { call(s, f, TEXTURE, &[t], &[], &[]) }?;
        unsafe { call(s, f, UNLOCK, &[tv.p[1]], &[2], &[]) }?;
    }
    if !unsafe { (*si).light_map }.is_null() || !unsafe { (*si).fog_map }.is_null() {
        unsafe { call(s, f, LIGHT_FINISH, &[], &[], &[]) }?;
    }
    Ok(())
}
unsafe fn frame(s: &dyn DrawOps, f: *mut FSceneNode) -> Result {
    unsafe { call(s, f, FRAME, &[], &[], &[]) }?;
    let mut child = unsafe { (*f).child };
    while !child.is_null() {
        unsafe { frame(s, child) }?;
        child = unsafe { (*child).sibling }
    }
    if !unsafe { (*f).draw[0] }.is_null() {
        unsafe { call(s, f, CLEAR, &[], &[], &[]) }?;
    }
    let mut lists = [ptr::null_mut::<*mut FBspDrawList>(); 3];
    let mut counts = [0usize; 3];
    for pass in 0..3 {
        let mut d = unsafe { (*f).draw[pass] };
        while !d.is_null() {
            counts[pass] += 1;
            d = unsafe { (*d).next }
        }
        lists[pass] =
            unsafe { allocate(s, (counts[pass] * core::mem::size_of::<*mut FBspDrawList>()) as i32) }?.cast();
        d = unsafe { (*f).draw[pass] };
        let mut i = 0;
        while !d.is_null() {
            unsafe { *lists[pass].add(i) = d };
            i += 1;
            d = unsafe { (*d).next }
        }
    }
    for i in 0..counts[0] / 2 {
        unsafe { ptr::swap(lists[0].add(i), lists[0].add(counts[0] - 1 - i)) }
    }
    unsafe { sort(lists[1], counts[1], |a, b| (*a).key.wrapping_sub((*b).key)) };
    let mut n = 0;
    let mut sprite = unsafe { (*f).sprite };
    while !sprite.is_null() {
        n += 1;
        sprite = unsafe { (*sprite).render_next }
    }
    let sprites = unsafe { allocate(s, (n * core::mem::size_of::<SpriteKey>()) as i32) }?.cast::<SpriteKey>();
    let info = unsafe { call(s, f, FRAME, &[], &[], &[]) }?;
    let span = info.n[0] != 0;
    sprite = unsafe { (*f).sprite };
    let mut i = 0;
    while !sprite.is_null() {
        let class = if span {
            0
        } else {
            let class =
                unsafe { actor(s, f, (*sprite).actor) }?.p[0].cast::<hp2_abi::engine::generated::UObject>();
            unsafe { (*class).index }
        };
        unsafe { *sprites.add(i) = SpriteKey { sprite, class } };
        i += 1;
        sprite = unsafe { (*sprite).render_next }
    }
    if !span {
        unsafe {
            sort(sprites, n, |a, b| {
                if a.class < b.class {
                    -1
                } else if a.class > b.class {
                    1
                } else {
                    0
                }
            })
        }
    }
    for pass in 0..3 {
        for index in 0..counts[pass] {
            let draw = unsafe { *lists[pass].add(index) };
            if pass == 2 && span {
                let info = unsafe { call(s, f, FRAME, &[], &[], &[]) }?;
                let plane = unsafe { (*info.p[0].cast::<FBspNode>().add((*draw).i_node as usize)).plane };
                let side = plane_dot(plane, unsafe { (*f).coords.origin });
                let mut i = 0;
                while i < n {
                    let sp = unsafe { (*sprites.add(i)).sprite };
                    let a = unsafe { actor(s, f, (*sp).actor) }?;
                    if plane_dot(plane, vec(&a.f)) * side < 0.0
                        && unsafe {
                            crate::span::box_is_visible(&(*draw).span, (*sp).x1, (*sp).y1, (*sp).x2, (*sp).y2)
                        } != 0
                    {
                        unsafe { call(s, f, DRAW_SPRITE, &[sp.cast()], &[], &[]) }?;
                        n -= 1;
                        unsafe { ptr::copy(sprites.add(i + 1), sprites.add(i), n - i) };
                    } else {
                        i += 1
                    }
                }
            }
            unsafe { surface(s, f, draw, pass as i32) }?;
        }
        if pass > if span { 1 } else { 0 } {
            for i in 0..n {
                let sp = unsafe { (*sprites.add(i)).sprite };
                let a = unsafe { actor(s, f, (*sp).actor) }?;
                if !span {
                    let translucent = a.n[0] == 3 || a.f[3] < 1.0;
                    if pass != if translucent { 2 } else { 1 } {
                        continue;
                    }
                }
                if a.n[1] == 0 {
                    unsafe { call(s, f, DRAW_SPRITE, &[sp.cast()], &[], &[]) }?;
                } else {
                    let mut j = 0;
                    loop {
                        if j >= unsafe { (*sp).child_count } {
                            break;
                        }
                        let child = unsafe { *(*sp).children.add(j as usize) };
                        unsafe { call(s, f, DRAW_SPRITE, &[child.cast()], &[], &[]) }?;
                        j += 1
                    }
                }
            }
        }
    }
    unsafe { coronas(s, f) }?;
    if unsafe { call(s, f, SKY, &[], &[], &[]) }?.n[0] != 0 {
        unsafe { call(s, f, CLEAR, &[], &[], &[]) }?;
    }
    unsafe { call(s, f, FINISH, &[], &[], &[]) }?;
    Ok(())
}
struct CleanupDrawOps<'a> {
    inner: &'a dyn DrawOps,
    locks: [core::cell::Cell<(*mut c_void, i32, *mut FSceneNode)>; 4],
    lock_count: core::cell::Cell<usize>,
}
impl DrawOps for CleanupDrawOps<'_> {
    unsafe fn push(&self, bytes: usize) -> core::result::Result<*mut u8, RenderError> {
        unsafe { self.inner.push(bytes) }
    }
    unsafe fn call(
        &self,
        op: DrawOperation,
        frame: *mut FSceneNode,
        packet: &mut Hp2ScenePipelineDrawPacket,
    ) -> core::result::Result<(), RenderError> {
        unsafe { self.inner.call(op, frame, packet) }?;
        let count = self.lock_count.get();
        if op == DrawOperation::Lock {
            if count == self.locks.len() {
                let mut unlock = Hp2ScenePipelineDrawPacket::default();
                unlock.p[0] = packet.p[0];
                unlock.n[0] = packet.n[0];
                // SAFETY: this successful lock was not retained because the
                // fixed cleanup list is full, so immediately release it.
                let _ = unsafe { self.inner.call(DrawOperation::Unlock, frame, &mut unlock) };
                return Err(RenderError);
            }
            self.locks[count].set((packet.p[0], packet.n[0], frame));
            self.lock_count.set(count + 1);
        } else if op == DrawOperation::Unlock {
            let lock = (packet.p[0], packet.n[0]);
            if let Some(index) = self.locks[..count].iter().position(|entry| {
                let (texture, slot, _) = entry.get();
                (texture, slot) == lock
            }) {
                self.lock_count.set(count - 1);
                self.locks[index].set(self.locks[count - 1].get());
            }
        }
        Ok(())
    }
}
impl Drop for CleanupDrawOps<'_> {
    fn drop(&mut self) {
        while self.lock_count.get() != 0 {
            let count = self.lock_count.get() - 1;
            self.lock_count.set(count);
            let (texture, slot, frame) = self.locks[count].get();
            let mut packet = Hp2ScenePipelineDrawPacket::default();
            packet.p[0] = texture;
            packet.n[0] = slot;
            // SAFETY: every entry was acquired by a successful Lock call during
            // this synchronous traversal and remains owned by the host context.
            let _ = unsafe { self.inner.call(DrawOperation::Unlock, frame, &mut packet) };
        }
    }
}
/// Runs the complete shared scene graph through a typed Native/Core host.
///
/// # Safety
/// `f` and every object referenced by it must remain live for this traversal.
pub unsafe fn draw_frame_with(s: &dyn DrawOps, f: *mut FSceneNode) -> core::result::Result<(), RenderError> {
    let cleanup = CleanupDrawOps {
        inner: s,
        locks: core::array::from_fn(|_| {
            core::cell::Cell::new((core::ptr::null_mut(), 0, core::ptr::null_mut()))
        }),
        lock_count: core::cell::Cell::new(0),
    };
    unsafe { frame(&cleanup, f) }
}
/// Native ABI adapter for the shared complete scene draw policy.
///
/// # Safety
/// Services and all objects referenced by `f` must remain live for the call.
pub unsafe fn hp2_scene_pipeline_draw_frame(
    s: *const Hp2ScenePipelineDrawServices,
    f: *mut FSceneNode,
) -> i32 {
    let host = NativeDrawOps(unsafe { &*s });
    unsafe { draw_frame_with(&host, f) }.is_ok() as i32
}
#[cfg(test)]
mod lumos_contract_tests;
