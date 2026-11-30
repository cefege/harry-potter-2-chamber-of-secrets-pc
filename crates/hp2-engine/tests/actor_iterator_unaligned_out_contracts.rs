//! `TraceActors` writes its `out Actor` through script frame storage, which is only 4-byte
//! aligned. With debug assertions a plain `*out_actor = ...` store is a non-unwinding
//! "misaligned pointer dereference" abort (found by the bulk script-binding differential, whose
//! `BeginState` script reached the iterator). Both the hit and the exhaustion store must work
//! at a 4-mod-8 address.

use hp2_abi::engine::generated::FCheckResult;
use hp2_abi::FVector;
use hp2_engine::actor_iterator;
use std::ffi::c_void;

#[repr(C, align(8))]
struct FrameBytes([u8; 48]);

const ACTOR_AT: usize = 4;
const LOCATION_AT: usize = 12;
const NORMAL_AT: usize = 24;

#[test]
fn trace_actors_stores_outputs_through_four_byte_aligned_frame_slots() {
    let mut first_actor = 0_u8;
    let mut second_actor = 0_u8;
    let mut second: FCheckResult = unsafe { std::mem::zeroed() };
    let mut first: FCheckResult = unsafe { std::mem::zeroed() };
    first.next = (&mut second as *mut FCheckResult).cast::<c_void>();
    first.actor = (&mut first_actor as *mut u8).cast::<c_void>();
    first.location = FVector { x: 1.0, y: 2.0, z: 3.0 };
    first.normal = FVector { x: 4.0, y: 5.0, z: 6.0 };
    second.actor = (&mut second_actor as *mut u8).cast::<c_void>();
    second.location = FVector { x: 7.0, y: 8.0, z: 9.0 };
    second.normal = FVector { x: 10.0, y: 11.0, z: 12.0 };

    let mut frame = FrameBytes([0xAA; 48]);
    let base = frame.0.as_mut_ptr();
    let out_actor = unsafe { base.add(ACTOR_AT) }.cast::<*mut c_void>();
    let location = unsafe { base.add(LOCATION_AT) }.cast::<FVector>();
    let normal = unsafe { base.add(NORMAL_AT) }.cast::<FVector>();
    assert_eq!(out_actor as usize % 8, 4, "the fixture must be misaligned for 8-byte stores");

    let mut hit = (&mut first as *mut FCheckResult).cast::<c_void>();
    unsafe { actor_iterator::trace_actors_next(&mut hit, out_actor, location, normal) }.unwrap();
    assert_eq!(unsafe { out_actor.read_unaligned() }, first.actor);
    assert_eq!(hit, first.next);
    let at = unsafe { location.read_unaligned() };
    assert_eq!((at.x, at.y, at.z), (1.0, 2.0, 3.0));

    unsafe { actor_iterator::trace_actors_next(&mut hit, out_actor, location, normal) }.unwrap();
    assert_eq!(unsafe { out_actor.read_unaligned() }, second.actor);
    assert!(hit.is_null());

    // Exhaustion stores a null actor and leaves location/normal untouched.
    unsafe { actor_iterator::trace_actors_next(&mut hit, out_actor, location, normal) }.unwrap();
    assert!(unsafe { out_actor.read_unaligned() }.is_null());
    let at = unsafe { location.read_unaligned() };
    let direction = unsafe { normal.read_unaligned() };
    assert_eq!((at.x, at.y, at.z), (7.0, 8.0, 9.0));
    assert_eq!((direction.x, direction.y, direction.z), (10.0, 11.0, 12.0));
}
