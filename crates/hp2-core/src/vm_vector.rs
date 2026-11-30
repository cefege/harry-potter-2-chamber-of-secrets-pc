//! Vector/rotator script arithmetic, axis publication, and random draw policy.
//! By-value handlers, compound assignments and axes own raw-frame evaluation.
//! Other reference operations and RNG retain their native parsing/scope contracts.

use crate::math::{self, FRotator, NUM_ANGLES, add_rn, dot3, fmadd_rn, mul_rn, scale, sub};
use crate::{vm_bytecode, vm_frame, vm_registry::Hp2VmNativeHandler};
use hp2_abi::{FCoords, FVector, engine::generated::FFrame};
use std::{ffi::c_void, mem::MaybeUninit};

/// Read either three-component constant without finishing function arguments.
///
/// # Safety
/// Frame has a live writable Code slot. Before each component read its live
/// cursor addresses four initialized bytes; result addresses twelve writable,
/// four-byte-aligned bytes. Result may overlap source bytes or frame fields.
#[inline]
pub unsafe fn execute_constant(frame: *mut FFrame, result: *mut u32) {
    unsafe {
        let cursor = std::ptr::addr_of_mut!((*frame).code);
        for component in 0..3 {
            // Reload and advance Code before each store: an earlier component
            // can change the next source word or the cursor itself.
            let word = vm_bytecode::read::<u32>(cursor);
            result.add(component).write(word);
        }
    }
}

fn v(x: f32, y: f32, z: f32) -> FVector {
    FVector { x, y, z }
}

// Unlike the other cross-product callsite in math.rs, UnCorSc's ARM64 object
// negates B before multiplying (fneg/fmul/fmla), not the rounded product.
fn cross(a: FVector, b: FVector) -> FVector {
    v(
        fmadd_rn(b.z, a.y, mul_rn(a.z, -b.y)),
        fmadd_rn(b.x, a.z, mul_rn(a.x, -b.z)),
        fmadd_rn(a.x, b.y, mul_rn(-b.x, a.y)),
    )
}

pub fn vector(op: u32, a: FVector, b: FVector, s: f32) -> FVector {
    match op {
        211 => v(-a.x, -a.y, -a.z),
        212 | 213 | 221 => v(mul_rn(a.x, s), mul_rn(a.y, s), mul_rn(s, a.z)),
        296 => v(mul_rn(a.x, b.x), mul_rn(a.y, b.y), mul_rn(a.z, b.z)),
        297 => v(mul_rn(b.x, a.x), mul_rn(b.y, a.y), mul_rn(b.z, a.z)),
        214 | 222 => {
            let r = 1.0f32 / s;
            v(mul_rn(a.x, r), mul_rn(a.y, r), mul_rn(r, a.z))
        }
        215 => v(add_rn(a.x, b.x), add_rn(a.y, b.y), add_rn(a.z, b.z)),
        223 => v(add_rn(b.x, a.x), add_rn(b.y, a.y), add_rn(b.z, a.z)),
        216 | 224 => sub(a, b),
        220 => cross(a, b),
        226 => math::vector_safe_normal(a),
        300 => {
            let n = math::vector_safe_normal(b);
            // The script intrinsic doubles the normal first. MirrorByVector
            // doubles the dot instead and is observably different on overflow.
            let twice = v(add_rn(n.x, n.x), add_rn(n.y, n.y), add_rn(n.z, n.z));
            sub(a, scale(twice, dot3(n, a)))
        }
        _ => panic!("invalid vector native {op}"),
    }
}

pub fn vector_compare(op: u32, a: FVector, b: FVector) -> u32 {
    let equal = a.x == b.x && a.y == b.y && a.z == b.z;
    u32::from(match op {
        217 => equal,
        218 => !equal,
        _ => panic!("invalid vector comparison {op}"),
    })
}

pub fn vector_float(op: u32, a: FVector, b: FVector) -> f32 {
    match op {
        219 => dot3(a, b),
        225 => (dot3(a, a) as f64).sqrt() as f32,
        _ => panic!("invalid vector scalar native {op}"),
    }
}

/// # Safety
/// Operands/results are live aligned vector slots; they may overlap. All reads
/// finish before assignment, and the result is published after the lvalue.
pub unsafe fn vector_assign(
    op: u32,
    a: *mut FVector,
    b: *const FVector,
    s: f32,
    result: *mut FVector,
) {
    unsafe {
        let old = a.read();
        let rhs = if b.is_null() {
            v(0.0, 0.0, 0.0)
        } else {
            b.read()
        };
        let value = vector(op, old, rhs, s);
        a.write(value);
        result.write(value);
    }
}

pub fn rotator(op: u32, a: FRotator, b: FRotator, s: f32) -> FRotator {
    match op {
        287 | 288 | 289 | 290 | 291 => {
            let s = if op == 289 || op == 291 {
                1.0f32 / s
            } else {
                s
            };
            // UnGnuG appRound is truncation; ARM64 SCVTF/FMUL/FCVTZS
            // saturates overflow/infinity and converts NaN to zero.
            FRotator {
                pitch: (s * a.pitch as f32) as i32,
                yaw: (s * a.yaw as f32) as i32,
                roll: (s * a.roll as f32) as i32,
            }
        }
        316 | 318 => FRotator {
            pitch: a.pitch.wrapping_add(b.pitch),
            yaw: a.yaw.wrapping_add(b.yaw),
            roll: a.roll.wrapping_add(b.roll),
        },
        317 | 319 => FRotator {
            pitch: a.pitch.wrapping_sub(b.pitch),
            yaw: a.yaw.wrapping_sub(b.yaw),
            roll: a.roll.wrapping_sub(b.roll),
        },
        1031 => FRotator {
            pitch: a.pitch as i16 as i32,
            yaw: a.yaw as i16 as i32,
            roll: a.roll as i16 as i32,
        },
        _ => panic!("invalid rotator native {op}"),
    }
}

pub fn rotator_compare(op: u32, a: FRotator, b: FRotator) -> u32 {
    u32::from(match op {
        142 => a == b,
        203 => a != b,
        _ => panic!("invalid rotator comparison {op}"),
    })
}

/// # Safety
/// Operands/result are aligned live rotator slots, possibly overlapping.
pub unsafe fn rotator_assign(
    op: u32,
    a: *mut FRotator,
    b: *const FRotator,
    s: f32,
    result: *mut FRotator,
) {
    unsafe {
        let old = a.read();
        let rhs = if b.is_null() {
            FRotator::default()
        } else {
            b.read()
        };
        let value = rotator(op, old, rhs, s);
        a.write(value);
        result.write(value);
    }
}

// ARM FMSUB computes c - a*b. Keeping the instruction explicit preserves NaN
// sign and zero behavior in the compiled FCoords::operator*=(FRotator).
#[cfg(target_arch = "aarch64")]
fn fmsub(a: f32, b: f32, c: f32) -> f32 {
    let r;
    unsafe {
        std::arch::asm!("fmsub {r:s}, {a:s}, {b:s}, {c:s}", r = lateout(vreg) r, a = in(vreg) a, b = in(vreg) b, c = in(vreg) c, options(pure, nomem, nostack));
    }
    r
}
#[cfg(not(target_arch = "aarch64"))]
fn fmsub(a: f32, b: f32, c: f32) -> f32 {
    (-a).mul_add(b, c)
}

pub fn axes(rot: FRotator, unaxes: bool, trig: &[f32; NUM_ANGLES]) -> FCoords {
    if !unaxes {
        return math::coords_div_rotator(&math::unit_coords(), rot, trig);
    }
    let sin = |r: i32| trig[((r as u32 >> 2) & 16383) as usize];
    let cos = |r: i32| sin(r.wrapping_add(16384));
    let (sy, cy, sp, cp, sr, cr) = (
        sin(rot.yaw),
        cos(rot.yaw),
        sin(rot.pitch),
        cos(rot.pitch),
        sin(rot.roll),
        cos(rot.roll),
    );
    let transform = |a: FVector| {
        // Yaw, then pitch, then roll. Do not simplify zero products: the
        // original full coordinate multiplications preserve signed zero/NaN.
        let y = v(
            fmadd_rn(a.z, 0.0, fmadd_rn(a.x, cy, mul_rn(sy, a.y))),
            fmadd_rn(a.z, 0.0, fmsub(a.x, sy, mul_rn(cy, a.y))),
            add_rn(a.z, fmadd_rn(a.x, 0.0, mul_rn(a.y, 0.0))),
        );
        let t = mul_rn(y.y, 0.0);
        let p = v(
            fmadd_rn(y.z, sp, fmadd_rn(y.x, cp, t)),
            fmadd_rn(y.z, 0.0, fmadd_rn(y.x, 0.0, y.y)),
            fmadd_rn(y.z, cp, fmsub(y.x, sp, t)),
        );
        v(
            fmadd_rn(p.z, 0.0, add_rn(mul_rn(p.y, 0.0), p.x)),
            fmsub(p.z, sr, fmadd_rn(p.x, 0.0, mul_rn(p.y, cr))),
            fmadd_rn(p.z, cr, fmadd_rn(p.x, 0.0, mul_rn(p.y, sr))),
        )
    };
    let unit = math::unit_coords();
    FCoords {
        origin: unit.origin,
        x_axis: transform(unit.x_axis),
        y_axis: transform(unit.y_axis),
        z_axis: transform(unit.z_axis),
    }
}

pub fn rotate(a: FVector, rot: FRotator, unrotate: bool, trig: &[f32; NUM_ANGLES]) -> FVector {
    let c = axes(rot, unrotate, trig);
    v(dot3(a, c.x_axis), dot3(a, c.y_axis), dot3(a, c.z_axis))
}

/// # Safety
/// Output slots are live aligned vectors and may alias; X, Y, Z publish in order.
pub unsafe fn write_axes(c: FCoords, x: *mut FVector, y: *mut FVector, z: *mut FVector) {
    unsafe {
        x.write(c.x_axis);
        y.write(c.y_axis);
        z.write(c.z_axis);
    }
}

/// # Safety
/// X/Y/Z are readable/writable aligned vectors, possibly aliased. Snapshot all
/// three rows before publishing any part of the inverse.
pub unsafe fn invert(x: *mut FVector, y: *mut FVector, z: *mut FVector) {
    unsafe {
        let c = FCoords {
            origin: v(0.0, 0.0, 0.0),
            x_axis: x.read(),
            y_axis: y.read(),
            z_axis: z.read(),
        };
        write_axes(math::coords_inverse(&c), x, y, z);
    }
}

pub fn ortho_rotation(x: FVector, y: FVector, z: FVector, trig: &[f32; NUM_ANGLES]) -> FRotator {
    math::coords_ortho_rotation(
        &FCoords {
            origin: v(0.0, 0.0, 0.0),
            x_axis: x,
            y_axis: y,
            z_axis: z,
        },
        trig,
    )
}

/// Evaluate OrthoRotation's three vector axes, then publish the derived rotator.
///
/// # Safety
/// Frame/code/table satisfy vm_frame::step_raw. Result is twelve-byte aligned
/// and writable for an FRotator. No references span argument/debug reentry.
pub unsafe fn execute_ortho_rotation(
    frame: *mut FFrame,
    result: *mut c_void,
    native_table: *const Hp2VmNativeHandler,
) -> Result<(), i32> {
    unsafe {
        let mut x = MaybeUninit::<FVector>::uninit();
        let mut y = MaybeUninit::<FVector>::uninit();
        let mut z = MaybeUninit::<FVector>::uninit();
        vm_frame::step_argument(frame, x.as_mut_ptr().cast(), native_table)?;
        vm_frame::step_argument(frame, y.as_mut_ptr().cast(), native_table)?;
        vm_frame::step_argument(frame, z.as_mut_ptr().cast(), native_table)?;
        vm_frame::finish_arguments(frame, native_table)?;
        result.cast::<FRotator>().write(ortho_rotation(
            x.assume_init(),
            y.assume_init(),
            z.assume_init(),
            math::trig_table(),
        ));
        Ok(())
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2VmVectorRandServices {
    pub rand: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    pub frand: unsafe extern "C" fn(*mut c_void, *mut f32) -> i32,
}
fn status(s: i32) -> Result<(), i32> {
    if s == 0 { Ok(()) } else { Err(s) }
}

/// # Safety
/// Called inside the native RNG trace scope. Services catch native exceptions;
/// result stays live across callbacks. On failure no output is published.
pub unsafe fn random_vector(
    context: *mut c_void,
    result: *mut FVector,
    services: Hp2VmVectorRandServices,
) -> Result<(), i32> {
    unsafe {
        loop {
            let (mut x, mut y, mut z) = (0.0, 0.0, 0.0);
            status((services.frand)(context, &mut x))?;
            status((services.frand)(context, &mut y))?;
            status((services.frand)(context, &mut z))?;
            let a = v(
                x.mul_add(2.0, -1.0),
                y.mul_add(2.0, -1.0),
                z.mul_add(2.0, -1.0),
            );
            let sq = dot3(a, a);
            if sq > 1.0 {
                continue;
            }
            // UnsafeNormal, deliberately accepting zero and unordered NaNs.
            let s = (1.0f64 / (sq as f64).sqrt()) as f32;
            result.write(scale(a, s));
            return Ok(());
        }
    }
}

/// # Safety
/// Same scope/error contract as random_vector. Draw order is yaw, pitch, roll;
/// false bRoll consumes only two draws. Native trace occurs inside each draw.
pub unsafe fn random_rotator(
    context: *mut c_void,
    roll: u32,
    result: *mut FRotator,
    services: Hp2VmVectorRandServices,
) -> Result<(), i32> {
    unsafe {
        let (mut yaw, mut pitch, mut r) = (0, 0, 0);
        status((services.rand)(context, &mut yaw))?;
        status((services.rand)(context, &mut pitch))?;
        if roll != 0 {
            status((services.rand)(context, &mut r))?;
        }
        let angle = |n: i32| n.wrapping_mul(2) % 65535;
        result.write(FRotator {
            pitch: angle(pitch),
            yaw: angle(yaw),
            roll: angle(r),
        });
        Ok(())
    }
}

static mut VECTOR_RAND_SERVICES: Option<Hp2VmVectorRandServices> = None;

/// # Safety
/// Engine-thread serialized. Callbacks remain live until all calls using this
/// publication finish. Publication invokes no callbacks.
pub unsafe fn publish_services(value: Hp2VmVectorRandServices) {
    unsafe {
        (&raw mut VECTOR_RAND_SERVICES).write(Some(value));
    }
}

/// # Safety
/// Serialized with publication.
pub unsafe fn published_services() -> Result<Hp2VmVectorRandServices, i32> {
    unsafe { (&raw const VECTOR_RAND_SERVICES).read().ok_or(1) }
}
