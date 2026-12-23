use hp2_abi::engine::generated::FFrame;
use hp2_core::vm_registry::{Hp2VmNativeHandler, NATIVE_COUNT};
use hp2_core::{ansi_math, vm_scalar as vm};
use std::cell::RefCell;
use std::ffi::c_void;

#[test]
fn booleans_normalize_all_nonzero_bits() {
    for a in [0, 1, 2, 0x8000_0000, u32::MAX] {
        assert_eq!(vm::boolean(129, a, 0), u32::from(a == 0));
        for b in [0, 1, 2, 0x8000_0000, u32::MAX] {
            assert_eq!(vm::boolean(242, a, b), u32::from((a == 0) == (b == 0)));
            for op in [131, 243] {
                assert_eq!(vm::boolean(op, a, b), u32::from((a == 0) != (b == 0)));
            }
        }
    }
}

#[test]
fn integer_machine_boundaries_division_shifts_and_selection() {
    let cases = [
        (141, i32::MIN, 0, i32::MAX),
        (143, i32::MIN, 0, i32::MIN),
        (144, i32::MAX, 2, -2),
        (145, i32::MIN, -1, i32::MIN),
        (145, i32::MIN, 0, 0),
        (145, -7, 3, -2),
        (145, 7, -3, -2),
        (146, i32::MAX, 1, i32::MIN),
        (147, i32::MIN, 1, i32::MAX),
        (148, 1, -1, i32::MIN),
        (148, 7, 32, 7),
        (149, i32::MIN, 31, -1),
        (149, i32::MIN, 32, i32::MIN),
        (196, i32::MIN, -1, 1),
        (196, -1, 32, -1),
        (156, 0x55, 0x33, 0x11),
        (157, 0x55, 0x33, 0x66),
        (158, 0x55, 0x33, 0x77),
        (249, i32::MIN, i32::MAX, i32::MIN),
        (250, i32::MIN, i32::MAX, i32::MAX),
    ];
    for (op, a, b, expected) in cases {
        assert_eq!(vm::integer(op, a, b, 0), expected, "native {op}");
    }
    for a in [i32::MIN, -1, 0, 1, i32::MAX] {
        for b in [i32::MIN, -1, 0, 1, i32::MAX] {
            for (op, expected) in [
                (150, a < b),
                (151, a > b),
                (152, a <= b),
                (153, a >= b),
                (154, a == b),
                (155, a != b),
            ] {
                assert_eq!(vm::integer(op, a, b, 0), i32::from(expected));
            }
        }
    }
    // Clamp is nested comparisons, not a validated/sorted range.
    assert_eq!(vm::integer(251, 4, 10, 2), 10);
    assert_eq!(vm::integer(251, 12, 10, 2), 2);
    assert_eq!(vm::integer(251, 5, 0, 10), 5);
}

#[test]
fn byte_mutations_narrow_and_publish_after_lvalue() {
    for (op, old, rhs, new, returned) in [
        (133, 200, 2, 144, 144),
        (134, 255, 2, 127, 127),
        (134, 255, 0, 255, 0),
        (135, 250, 10, 4, 4),
        (136, 0, 1, 255, 255),
        (137, 255, 0, 0, 0),
        (138, 0, 0, 255, 255),
        (139, 255, 0, 0, 255),
        (140, 0, 0, 255, 0),
    ] {
        let mut a = old;
        let mut result = 99;
        unsafe { vm::byte_assign(op, &mut a, rhs, &mut result) };
        assert_eq!((a, result), (new, returned), "native {op}");
        let mut aliased = old;
        let p = &raw mut aliased;
        unsafe { vm::byte_assign(op, p, rhs, p) };
        assert_eq!(aliased, returned, "publication wins alias for native {op}");
    }
    // A zero denominator does not touch the lvalue at all.
    let mut result = 99;
    unsafe { vm::byte_assign(134, std::ptr::null_mut(), 0, &mut result) };
    assert_eq!(result, 0);
}

#[test]
fn integer_lvalue_rounding_zero_division_and_aliases() {
    for (op, old, b, f, expected, returned) in [
        (159, 16_777_217, 0, 1.0, 16_777_216, 16_777_216),
        (159, 3, 0, 1.5, 4, 4),
        (159, i32::MAX, 0, 2.0, i32::MAX, i32::MAX),
        (159, -2, 0, f32::INFINITY, i32::MIN, i32::MIN),
        (159, 5, 0, f32::NAN, 0, 0),
        (160, 17, 0, -0.0, 0, 0),
        (160, -7, 0, 2.0, -3, -3),
        (160, 17, 0, f32::NAN, 0, 0),
        (161, i32::MAX, 1, 0.0, i32::MIN, i32::MIN),
        (162, i32::MIN, 1, 0.0, i32::MAX, i32::MAX),
        (163, i32::MAX, 0, 0.0, i32::MIN, i32::MIN),
        (164, i32::MIN, 0, 0.0, i32::MAX, i32::MAX),
        (165, i32::MAX, 0, 0.0, i32::MIN, i32::MAX),
        (166, i32::MIN, 0, 0.0, i32::MAX, i32::MIN),
    ] {
        let mut a = old;
        let mut result = 99;
        unsafe { vm::integer_assign(op, &mut a, b, f, &mut result) };
        assert_eq!((a, result), (expected, returned), "native {op}");
        let mut a = old;
        let p = &raw mut a;
        unsafe { vm::integer_assign(op, p, b, f, p) };
        assert_eq!(a, returned, "native {op} alias");
    }
    // A captured address, not its pre-parser value: RHS/debug callbacks may
    // have changed the lvalue by the time the arithmetic native is entered.
    let mut a = 7;
    let p = &raw mut a;
    let rhs = a;
    a = 90;
    let mut result = 0;
    unsafe { vm::integer_assign(161, p, rhs, 0.0, &mut result) };
    assert_eq!((a, result), (97, 97));
}

#[test]
fn float_operations_preserve_ieee_selection_and_precision() {
    let negative_nan = f32::from_bits(0xffc1_2345);
    assert_eq!(vm::float(169, -0.0, 0.0, 0.0).to_bits(), 0);
    assert_eq!(vm::float(186, -0.0, 0.0, 0.0).to_bits(), 0x8000_0000);
    assert_eq!(
        vm::float(186, negative_nan, 0.0, 0.0).to_bits(),
        0x7fc1_2345
    );
    assert_eq!(vm::float(171, -0.0, 3.0, 0.0).to_bits(), 0x8000_0000);
    assert_eq!(vm::float(172, 1.0, -0.0, 0.0), f32::NEG_INFINITY);
    assert!(vm::float(172, 0.0, 0.0, 0.0).is_nan());
    assert_eq!(vm::float(173, -5.0, 2.0, 0.0), -1.0);
    assert!(vm::float(173, 5.0, 0.0, 0.0).is_nan());
    assert_eq!(vm::float(174, 16_777_216.0, 1.0, 0.0), 16_777_216.0);
    assert_eq!(vm::float(175, 9.0, 2.0, 0.0), 7.0);
    assert_eq!(vm::float(194, -3.0, 0.0, 0.0), 9.0);
    for op in [244, 245] {
        assert_eq!(vm::float(op, -0.0, 0.0, 0.0).to_bits(), 0x8000_0000);
        assert_eq!(vm::float(op, negative_nan, 2.0, 0.0), 2.0);
        assert_eq!(
            vm::float(op, 2.0, negative_nan, 0.0).to_bits(),
            negative_nan.to_bits()
        );
    }
    assert_eq!(vm::float(246, negative_nan, 0.0, 1.0), 1.0);
    assert_eq!(vm::float(246, 0.5, 2.0, 1.0), 2.0);
    for op in [176, 177, 178, 179, 180, 210] {
        assert_eq!(vm::float_compare(op, negative_nan, 1.0), 0);
    }
    assert_eq!(vm::float_compare(181, negative_nan, negative_nan), 1);
    assert_eq!(vm::float_compare(180, -0.0, 0.0), 1);
    assert_eq!(vm::float_compare(210, 0.0, 1.0e-4_f32), 1);
    assert_eq!(
        vm::float_compare(210, 0.0, f32::from_bits(1.0e-4_f32.to_bits() + 1)),
        0
    );
    for (op, old, rhs, expected) in [
        (182, 1.5, 2.0, 3.0),
        (183, 1.0, -0.0, f32::NEG_INFINITY),
        (184, 16_777_216.0, 1.0, 16_777_216.0),
        (185, -0.0, 0.0, -0.0),
    ] {
        let mut a = old;
        let mut result = 0.0;
        unsafe { vm::float_assign(op, &mut a, rhs, &mut result) };
        assert_eq!(a.to_bits(), expected.to_bits());
        assert_eq!(result.to_bits(), expected.to_bits());
        let p = &raw mut a;
        unsafe { vm::float_assign(op, p, rhs, p) };
        let arithmetic_op = match op {
            182 => 171,
            183 => 172,
            184 => 174,
            185 => 175,
            _ => unreachable!(),
        };
        assert_eq!(
            a.to_bits(),
            vm::float(arithmetic_op, expected, rhs, 0.0).to_bits()
        );
    }
}

#[test]
fn float_libm_uses_double_arguments_then_narrows() {
    for a in [-123.456_f32, -0.0, 0.0, 0.125, 0.9, 12.345] {
        for (op, function) in [
            (187, ansi_math::sin as fn(f64) -> f64),
            (188, ansi_math::cos),
            (189, ansi_math::tan),
            (190, ansi_math::atan),
            (191, ansi_math::exp),
            (192, ansi_math::loge),
            (193, ansi_math::sqrt),
        ] {
            let expected = function(a as f64) as f32;
            assert_eq!(
                vm::float(op, a, 0.0, 0.0).to_bits(),
                expected.to_bits(),
                "native {op}"
            );
        }
        assert_eq!(
            vm::float(170, a, 1.25, 0.0).to_bits(),
            (ansi_math::pow(a as f64, 1.25) as f32).to_bits()
        );
    }
}

#[test]
fn interpolation_keeps_native_fused_rounding() {
    // Product rounds to exactly one without contraction; FMADD retains -2^-46.
    let v = f32::from_bits(0x3f80_0001);
    let a = -1.0;
    let b = f32::from_bits(0xb400_0000);
    assert_eq!(
        vm::float(247, v, a, b).to_bits(),
        v.mul_add(b - a, a).to_bits()
    );
    assert_ne!(
        vm::float(247, v, a, b).to_bits(),
        (a + v * (b - a)).to_bits()
    );
    assert_eq!(vm::float(248, 0.0, 10.0, 20.0), 10.0);
    assert_eq!(vm::float(248, 1.0, 10.0, 20.0), 20.0);
    assert_eq!(vm::float(248, 0.25, 0.0, 1.0), 0.15625);
    assert_eq!(vm::float(248, 2.0, 0.0, 1.0), -4.0);
}

#[derive(Default)]
struct RandCtx {
    raw: i32,
    value: f32,
    rand_error: i32,
    trace_error: i32,
    traced: Option<(usize, usize, i32, i32, i32)>,
    events: Vec<&'static str>,
}

thread_local! {
    static RAND_CTX: RefCell<RandCtx> = RefCell::new(RandCtx::default());
}

unsafe extern "C" fn mock_rand(result: *mut i32) -> i32 {
    RAND_CTX.with(|c| {
        let mut c = c.borrow_mut();
        c.events.push("rand");
        unsafe { result.write(c.raw) };
        c.rand_error
    })
}
unsafe extern "C" fn mock_frand(result: *mut f32) -> i32 {
    RAND_CTX.with(|c| {
        let mut c = c.borrow_mut();
        c.events.push("frand");
        unsafe { result.write(c.value) };
        c.rand_error
    })
}
unsafe extern "C" fn mock_trace(
    object: *mut c_void,
    stack: *mut c_void,
    raw: i32,
    bound: i32,
    index: i32,
) -> i32 {
    RAND_CTX.with(|c| {
        let mut c = c.borrow_mut();
        c.events.push("trace");
        c.traced = Some((object as usize, stack as usize, raw, bound, index));
        c.trace_error
    })
}
static RAND_SERVICES: vm::Hp2VmScalarRandServices = vm::Hp2VmScalarRandServices {
    rand: mock_rand,
    frand: mock_frand,
    trace: mock_trace,
};

#[test]
fn random_draw_computes_modulo_and_orders_draw_before_trace_errors() {
    for (rand_error, trace_error, raw, bound) in [(0, 0, 23, 10), (7, 0, 23, 10), (0, 9, 23, 10)] {
        RAND_CTX.with(|c| {
            *c.borrow_mut() = RandCtx {
                raw,
                rand_error,
                trace_error,
                ..Default::default()
            }
        });
        let mut result = 99;
        let object = 0x10usize as *mut c_void;
        let stack = 0x20usize as *mut c_void;
        let status = unsafe { vm::random_draw(object, stack, bound, &mut result, &RAND_SERVICES) };
        if rand_error == 0 {
            assert_eq!(
                status,
                if trace_error == 0 {
                    Ok(())
                } else {
                    Err(trace_error)
                }
            );
            assert_eq!(result, raw % bound);
            RAND_CTX.with(|c| {
                let c = c.borrow();
                assert_eq!(c.events, ["rand", "trace"]);
                assert_eq!(
                    c.traced,
                    Some((object as usize, stack as usize, raw, bound, raw % bound))
                );
            });
        } else {
            assert_eq!(status, Err(rand_error));
            assert_eq!(result, 99);
            RAND_CTX.with(|c| assert_eq!(c.borrow().events, ["rand"]));
        }
    }
}

#[test]
fn random_float_writes_frand_output_and_propagates_errors() {
    for rand_error in [0, 7] {
        RAND_CTX.with(|c| {
            *c.borrow_mut() = RandCtx {
                value: -0.0,
                rand_error,
                ..Default::default()
            }
        });
        let mut result = 99.0_f32;
        let status = unsafe { vm::random_float(&mut result, &RAND_SERVICES) };
        assert_eq!(
            status,
            if rand_error == 0 {
                Ok(())
            } else {
                Err(rand_error)
            }
        );
        assert_eq!(
            result.to_bits(),
            if rand_error == 0 {
                (-0.0_f32).to_bits()
            } else {
                99.0_f32.to_bits()
            }
        );
        RAND_CTX.with(|c| assert_eq!(c.borrow().events, ["frand"]));
    }
}

unsafe extern "C" fn scalar_unexpected(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> i32 {
    99
}

#[repr(C)]
struct BoolInvocation {
    frame: FFrame,
    code: [u8; 32],
    table: [Hp2VmNativeHandler; NATIVE_COUNT],
    values: [u32; 2],
    calls: usize,
    fail_at: usize,
    nested: bool,
    output: u32,
}

impl BoolInvocation {
    fn new(lhs: u32, rhs: u32) -> Self {
        let mut code = [0; 32];
        code[..7].copy_from_slice(&[0x80, 0x18, 8, 0, 0x80, 0x16, 0x38]);
        code[12..16].copy_from_slice(&[0x81, 0x18, 4, 0]);
        Self {
            frame: FFrame {
                node: std::ptr::null_mut(),
                object: std::ptr::null_mut(),
                code: std::ptr::null_mut(),
                locals: std::ptr::null_mut(),
                parent: std::ptr::null_mut(),
            },
            code,
            table: [scalar_unexpected; NATIVE_COUNT],
            values: [lhs, rhs],
            calls: 0,
            fail_at: 0,
            nested: false,
            output: 99,
        }
    }

    fn prepare(&mut self) {
        self.frame.code = self.code.as_mut_ptr();
        self.table[0x80] = bool_operand;
        self.table[0x81] = bool_nested_operand;
    }
}

unsafe extern "C" fn bool_nested_operand(
    _: *mut c_void,
    _: *mut c_void,
    result: *mut c_void,
) -> i32 {
    unsafe { result.cast::<u32>().write(0x8000_0000) };
    0
}

unsafe extern "C" fn bool_operand(_: *mut c_void, frame: *mut c_void, result: *mut c_void) -> i32 {
    unsafe {
        let p = frame.cast::<BoolInvocation>();
        let index = (*p).calls;
        (*p).calls += 1;
        if (*p).output != 99 {
            return 98;
        }
        result.cast::<u32>().write((*p).values[index]);
        if index == 1 && (*p).nested {
            (*p).frame.code = std::ptr::addr_of_mut!((*p).code).cast::<u8>().add(12);
            let mut nested_result = 99;
            if let Err(error) = vm::execute_short_circuit::<132>(
                frame.cast(),
                &raw mut nested_result,
                std::ptr::addr_of!((*p).table).cast(),
            ) {
                return error;
            }
            if nested_result != 1 {
                return 97;
            }
        }
        if (*p).calls == (*p).fail_at { 37 } else { 0 }
    }
}

#[test]
fn direct_short_circuit_keeps_all_bool_bits_and_skips_rhs_side_effects_and_debug() {
    for or in [false, true] {
        for lhs in [0, 0x8000_0000] {
            for rhs in [0, 0x8000_0000] {
                let mut invocation = BoolInvocation::new(lhs, rhs);
                invocation.prepare();
                let p = &raw mut invocation;
                let status = unsafe {
                    let frame = std::ptr::addr_of_mut!((*p).frame);
                    let result = std::ptr::addr_of_mut!((*p).output);
                    let table = std::ptr::addr_of!((*p).table).cast();
                    if or {
                        vm::execute_short_circuit::<132>(frame, result, table)
                    } else {
                        vm::execute_short_circuit::<130>(frame, result, table)
                    }
                };
                let evaluates = (lhs == 0) == or;
                assert_eq!(status, Ok(()));
                assert_eq!(invocation.calls, if evaluates { 2 } else { 1 });
                assert_eq!(
                    invocation.output,
                    u32::from(if evaluates { rhs != 0 } else { lhs != 0 })
                );
                assert_eq!(invocation.frame.code, unsafe {
                    invocation
                        .code
                        .as_mut_ptr()
                        .add(if evaluates { 6 } else { 12 })
                });
            }
        }
    }
}

#[test]
fn direct_short_circuit_reentry_and_errors_preserve_live_cursor_and_unwritten_result() {
    for nested in [false, true] {
        for fail_at in 0..=2 {
            let mut invocation = BoolInvocation::new(2, 0);
            invocation.nested = nested;
            invocation.fail_at = fail_at;
            invocation.prepare();
            let p = &raw mut invocation;
            let status = unsafe {
                vm::execute_short_circuit::<130>(
                    std::ptr::addr_of_mut!((*p).frame),
                    std::ptr::addr_of_mut!((*p).output),
                    std::ptr::addr_of!((*p).table).cast(),
                )
            };
            assert_eq!(status, if fail_at == 0 { Ok(()) } else { Err(37) });
            assert_eq!(invocation.output, if fail_at == 0 { 0 } else { 99 });
            assert_eq!(invocation.calls, if fail_at == 1 { 1 } else { 2 });
            let offset = match (fail_at, nested) {
                (1, _) => 1,
                (2, false) => 5,
                (2, true) => 20,
                (_, false) => 6,
                (_, true) => 21,
            };
            assert_eq!(invocation.frame.code, unsafe {
                invocation.code.as_mut_ptr().add(offset)
            });
        }
    }
    let mut invocation = BoolInvocation::new(0, 2);
    invocation.code[2] = 0;
    invocation.fail_at = 2;
    invocation.prepare();
    let p = &raw mut invocation;
    unsafe {
        vm::execute_short_circuit::<130>(
            std::ptr::addr_of_mut!((*p).frame),
            std::ptr::addr_of_mut!((*p).output),
            std::ptr::addr_of!((*p).table).cast(),
        )
        .unwrap();
    }
    assert_eq!(invocation.calls, 1);
    assert_eq!(invocation.output, 0);
    assert_eq!(invocation.frame.code, unsafe {
        invocation.code.as_mut_ptr().add(4)
    });
}

// Adversarial GNatives callbacks exercise the parsing boundary, not a reflected
// property implementation. Real property-lvalue evidence remains native-mixed.
