//! Slice S3 owner contracts: the Actor query/timer/collision/trace natives and every actor `foreach`
//! iterator run on the frame-free `NativeCall` ABI. Each family is exercised through both callers —
//! the interpreted bytecode bridge (the Core VM marshals the call) and a compiled caller
//! (`execute_script_function`, or the public cursor types for iterators) — and the two must observe
//! the same values. The data-none cases author the retail declarations from
//! `s3_declared_natives`; the ignored retail case checks that table against the real `Engine.u`.

use hp2_abi::{
    FVector,
    engine::generated::{
        AActor, ALevelInfo, FFrame, TArrayRaw, UEngine, UFunction, ULevel, UObject, UProperty, UStruct,
    },
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, RuntimeResult},
    name_owner::FindName,
    script_call::{CallValue, OutDestination},
};
use hp2_core::{
    script_call::{CallStorage, NativeCall, NativeCaller},
    sha256::{self, Sha256Context},
};
use hp2_engine::{
    EngineOwner,
    actor_iterator::{ActorCursor, AllActorsCursor, TraceActorsCursor, VisibleCollidingCursor},
};
use std::{ffi::c_void, mem::MaybeUninit, path::PathBuf, ptr};

#[path = "s3_declared_natives/mod.rs"]
mod declared;

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

unsafe fn construct(access: CoreAccess<'_>, class: &str, outer: *mut UObject) -> *mut UObject {
    unsafe { access.construct_object(access.native_class(class).unwrap(), outer, 0, 0, ptr::null_mut()) }
        .unwrap()
}

unsafe fn set_array<T: Copy>(raw: *mut TArrayRaw, values: &[T]) {
    unsafe {
        array_storage::set(
            Hp2ArraySlots { data: &raw mut (*raw).data, num: &raw mut (*raw).num, max: &raw mut (*raw).max },
            values.len() as i32,
            size_of::<T>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        ptr::copy_nonoverlapping(values.as_ptr(), (*raw).data.cast(), values.len());
    }
}

fn fixture_owner(label: &str) -> (EngineOwner, PathBuf) {
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("{label}-{}", std::process::id()));
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System/Default.ini"), "").unwrap();
    std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
    // SAFETY: this isolated test executes only its own constructed script fixtures.
    let owner = unsafe {
        EngineOwner::new_for_script_fixtures(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output,
            log_file: Some(std::fs::File::create(root.join("runtime.log")).unwrap()),
        })
    }
    .unwrap();
    (owner, root)
}

const V0: FVector = FVector { x: 0., y: 0., z: 0. };
fn at(x: f32) -> FVector {
    FVector { x, y: 0., z: 0. }
}

/// `info, req, a, b, c, far, zone` in level order; positions are relative to `req` at x=100.
struct World {
    level: *mut ULevel,
    info: *mut AActor,
    req: *mut AActor,
    a: *mut AActor,
    b: *mut AActor,
    c: *mut AActor,
    far: *mut AActor,
    zone: *mut AActor,
}

impl World {
    fn names(&self, actors: &[*mut c_void]) -> String {
        actors
            .iter()
            .map(|&actor| {
                [
                    (self.info, "info"),
                    (self.req, "req"),
                    (self.a, "a"),
                    (self.b, "b"),
                    (self.c, "c"),
                    (self.far, "far"),
                    (self.zone, "zone"),
                ]
                .into_iter()
                .find(|(candidate, _)| candidate.cast::<c_void>() == actor)
                .map_or("?", |(_, name)| name)
            })
            .collect::<Vec<_>>()
            .join(",")
    }
}

unsafe fn world(access: CoreAccess<'_>) -> World {
    unsafe {
        let engine = construct(access, "Engine.GameEngine", access.transient_package()).cast::<UEngine>();
        hp2_engine::engine_owner::init(access, ptr::NonNull::new(engine).unwrap()).unwrap();
        let level = construct(access, "Engine.Level", access.transient_package()).cast::<ULevel>();
        (*level).base.engine = engine.cast();
        (*level).model = construct(access, "Engine.Model", level.cast()).cast();
        let info = construct(access, "Engine.LevelInfo", level.cast()).cast::<AActor>();
        let [req, a, b, c, far] =
            std::array::from_fn(|_| construct(access, "Engine.Actor", level.cast()).cast::<AActor>());
        let zone = construct(access, "Engine.ZoneInfo", level.cast()).cast::<AActor>();
        let actors = [info, req, a, b, c, far, zone];
        set_array(ptr::addr_of_mut!((*level).base.actors).cast(), &actors);
        for actor in actors {
            (*actor).x_level = level.cast();
            (*actor).level = info.cast::<ALevelInfo>().cast();
        }
        (*info).location = at(9000.);
        (*zone).location = at(9000.);
        (*far).location = at(5000.);
        (*req).location = at(100.);
        (*a).location = at(110.);
        (*b).location = at(120.);
        (*c).location = at(130.);
        (*a).owner = req.cast();
        (*b).owner = req.cast();
        (*c).owner = a.cast();
        (*b).base = req.cast();
        (*c).base = req.cast();
        ptr::addr_of_mut!((*req).touching).cast::<*mut AActor>().write_unaligned(c);
        ptr::addr_of_mut!((*req).touching).cast::<*mut AActor>().add(2).write_unaligned(a);
        (*a).region.zone = zone.cast();
        (*c).region.zone = zone.cast();
        World { level, info, req, a, b, c, far, zone }
    }
}

#[repr(C)]
struct Locals {
    out: *mut c_void,
    last: *mut c_void,
    location: FVector,
    normal: FVector,
}

/// Interpreted `foreach X(class, Out, ...)`: `Last = Out` per step, optionally `break` after the first.
/// `arguments` appends the call's argument bytes given the property indices of
/// `[Out, Last, HitLocation, HitNormal]`. Returns the locals and the VM result of both steps.
unsafe fn foreach(
    access: CoreAccess<'_>,
    receiver: *mut AActor,
    class: &str,
    name: &str,
    break_first: bool,
    arguments: impl FnOnce(&mut Vec<u8>, &[i32; 4]),
) -> (Locals, RuntimeResult<()>) {
    unsafe {
        let function = declared::new_caller(access, receiver.cast());
        declared::declared(access, class, name);
        let index = declared::find_decl(class, name).unwrap().index;
        let mut properties = [0_i32; 4];
        for (slot, (property_name, offset, size)) in
            [("Out", 0, 8), ("Last", 8, 8), ("HitLocation", 16, 12), ("HitNormal", 28, 12)]
                .into_iter()
                .enumerate()
        {
            let kind = if size == 8 { "Core.ObjectProperty" } else { "Core.FloatProperty" };
            let property = access
                .construct_object(
                    access.native_class(kind).unwrap(),
                    function.cast(),
                    access.intern_str(property_name, FindName::Add).unwrap(),
                    0,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*property).offset = offset;
            (*property).element_size = size;
            (*property).array_dim = 1;
            properties[slot] = (*property.cast::<UObject>()).index;
        }
        let mut code = vec![0x2f];
        code.extend(declared::native_opcode(index));
        arguments(&mut code, &properties);
        code.push(0x16);
        let word = code.len();
        code.extend([0, 0]);
        code.push(0x0f);
        code.push(0);
        code.extend(properties[1].to_le_bytes());
        code.push(0);
        code.extend(properties[0].to_le_bytes());
        let break_word = if break_first {
            code.push(0x06);
            let word = code.len();
            code.extend([0, 0]);
            Some(word)
        } else {
            None
        };
        code.push(0x31);
        let pop = code.len();
        code.push(0x30);
        code[word..word + 2].copy_from_slice(&(pop as u16).to_le_bytes());
        if let Some(word) = break_word {
            code[word..word + 2].copy_from_slice(&(pop as u16).to_le_bytes());
        }
        code.push(0x0b);
        set_array(ptr::addr_of_mut!((*function.cast::<UStruct>()).script).cast(), &code);
        let script = (*function.cast::<UStruct>()).script.data.cast::<u8>();
        let mut locals = Locals { out: ptr::null_mut(), last: ptr::null_mut(), location: V0, normal: V0 };
        let mut frame = FFrame {
            node: function.cast(),
            object: receiver.cast(),
            code: script,
            locals: (&raw mut locals).cast(),
            parent: ptr::null_mut(),
        };
        let result = access
            .execute_state_frame_step(&raw mut frame, ptr::null_mut())
            .and_then(|()| access.execute_state_frame_step(&raw mut frame, ptr::null_mut()));
        if result.is_ok() {
            assert_eq!(frame.code, script.add(pop + 1));
        }
        (locals, result)
    }
}

fn local(code: &mut Vec<u8>, property: i32) {
    code.push(0);
    code.extend(property.to_le_bytes());
}
fn object_const(code: &mut Vec<u8>, object: *mut UObject) {
    if object.is_null() {
        code.push(0x2a);
    } else {
        code.push(0x20);
        code.extend(unsafe { (*object).index }.to_le_bytes());
    }
}
fn float_const(code: &mut Vec<u8>, value: f32) {
    code.push(0x1e);
    code.extend(value.to_le_bytes());
}
fn vector_const(code: &mut Vec<u8>, value: FVector) {
    code.push(0x23);
    for component in [value.x, value.y, value.z] {
        code.extend(component.to_le_bytes());
    }
}

/// Compiled-caller drain of an actor cursor.
unsafe fn drain(access: CoreAccess<'_>, cursor: &mut ActorCursor) -> Vec<*mut c_void> {
    let mut found = Vec::new();
    let mut out: *mut c_void = ptr::null_mut();
    while unsafe { cursor.next(access, &raw mut out) }.unwrap() {
        found.push(out);
    }
    assert!(out.is_null(), "exhaustion writes a null actor");
    found
}

#[test]
fn actor_array_iterators_run_through_the_bridge_and_compiled_cursors() {
    let (owner, root) = fixture_owner("s3-iterators");
    let access = owner.access();
    unsafe {
        let w = world(access);
        let actor_class = access.native_class("Engine.Actor").unwrap().cast::<UObject>();
        let nn = |actor: *mut AActor| ptr::NonNull::new(actor).unwrap();
        let class_arg = |code: &mut Vec<u8>| object_const(code, actor_class);

        // (name, declaring class, receiver, bridge arguments, compiled cursor, expected visit order)
        type Build = Box<dyn Fn(*mut c_void) -> ActorCursor>;
        type Bridge<'a> = Box<dyn Fn(&mut Vec<u8>, &[i32; 4]) + 'a>;
        type Case<'a> = (&'static str, &'static str, *mut AActor, Bridge<'a>, Build, &'static [&'static str]);
        let cases: Vec<Case<'_>> = vec![
            (
                "ChildActors",
                "Engine.Actor",
                w.req,
                Box::new(|code, p| {
                    class_arg(code);
                    local(code, p[0]);
                }),
                {
                    let r = nn(w.req);
                    Box::new(move |class| ActorCursor::child_actors(r, class))
                },
                &["req", "a", "b", "c"],
            ),
            (
                "BasedActors",
                "Engine.Actor",
                w.req,
                Box::new(|code, p| {
                    class_arg(code);
                    local(code, p[0]);
                }),
                {
                    let r = nn(w.req);
                    Box::new(move |class| ActorCursor::based_actors(r, class))
                },
                &["b", "c"],
            ),
            (
                "TouchingActors",
                "Engine.Actor",
                w.req,
                Box::new(|code, p| {
                    class_arg(code);
                    local(code, p[0]);
                }),
                {
                    let r = nn(w.req);
                    Box::new(move |class| ActorCursor::touching_actors(r, class))
                },
                &["c", "a"],
            ),
            (
                "ZoneActors",
                "Engine.ZoneInfo",
                w.zone,
                Box::new(|code, p| {
                    class_arg(code);
                    local(code, p[0]);
                }),
                {
                    let r = nn(w.zone);
                    Box::new(move |class| ActorCursor::zone_actors(r, class))
                },
                &["a", "c"],
            ),
            // Omitted `Loc` resolves to the receiver's Location (100): strict `< 25` keeps req, a, b.
            (
                "RadiusActors",
                "Engine.Actor",
                w.req,
                Box::new(|code, p| {
                    class_arg(code);
                    local(code, p[0]);
                    float_const(code, 25.);
                    code.push(0x0b);
                }),
                {
                    let r = nn(w.req);
                    Box::new(move |class| ActorCursor::radius_actors(r, class, 25., at(100.)))
                },
                &["req", "a", "b"],
            ),
            // An explicit location replaces the receiver default.
            (
                "RadiusActors",
                "Engine.Actor",
                w.req,
                Box::new(|code, p| {
                    class_arg(code);
                    local(code, p[0]);
                    float_const(code, 25.);
                    vector_const(code, at(125.));
                }),
                {
                    let r = nn(w.req);
                    Box::new(move |class| ActorCursor::radius_actors(r, class, 25., at(125.)))
                },
                &["a", "b", "c"],
            ),
        ];
        for (name, declaring, receiver, bridge_args, cursor, expected) in cases {
            let mut compiled = cursor(actor_class.cast());
            let found = drain(access, &mut compiled);
            let text = w.names(&found);
            assert_eq!(text, expected.join(","), "{name} compiled-cursor visit order");

            // Interpreted foreach: same visit sequence's last element, exhaustion null, then break-first.
            let bridge_args = std::cell::RefCell::new(Some(bridge_args));
            let take = |code: &mut Vec<u8>, p: &[i32; 4]| (bridge_args.borrow().as_ref().unwrap())(code, p);
            let (locals, result) = foreach(access, receiver, declaring, name, false, |code, p| take(code, p));
            result.unwrap_or_else(|error| panic!("{name} interpreted foreach: {error}"));
            assert_eq!(
                locals.last,
                *found.last().unwrap(),
                "{name}: interpreted loop's last visit equals the compiled cursor's"
            );
            assert!(locals.out.is_null(), "{name}: interpreted exhaustion leaves the out actor null");
            let (locals, result) = foreach(access, receiver, declaring, name, true, |code, p| take(code, p));
            result.unwrap();
            assert_eq!(locals.last, found[0], "{name}: interpreted break after the first visit");
            assert_eq!(locals.out, found[0], "{name}: break leaves the live out lvalue at the first actor");
        }

        // A compiled caller has no foreach host: the native refuses instead of fabricating iteration.
        let error = declared::compiled(
            access,
            w.req.cast(),
            "Engine.Actor",
            "ChildActors",
            &[true, true],
            &[],
            |call| {
                call.set_object(CallValue::Argument(0), 0, actor_class).unwrap();
            },
            |_| (),
        )
        .unwrap_err();
        assert!(error.to_string().contains("Actor iterator natives need a foreach caller"), "{error}");
    }
    owner.shutdown().unwrap();
    std::fs::write(root.join("report.txt"), "data_profile=data-none\ninterpreted_foreach_and_compiled_cursor_order=ok\nomitted_location_default=ok\ncompiled_caller_without_host_rejected=ok\n").unwrap();
}

#[test]
fn all_actors_cursor_matches_the_interpreted_foreach() {
    let (owner, root) = fixture_owner("s3-all-actors");
    let access = owner.access();
    unsafe {
        let w = world(access);
        let actor_class = access.native_class("Engine.Actor").unwrap().cast::<UObject>();
        let tag = access.intern_str("S3Tag", FindName::Add).unwrap();
        for actor in [w.b, w.far] {
            ptr::addr_of_mut!((*actor).tag).cast::<i32>().write_unaligned(tag);
        }
        let mut cursor = AllActorsCursor::new(ptr::NonNull::new(w.req).unwrap(), actor_class.cast(), tag);
        let mut out: *mut c_void = ptr::null_mut();
        let mut found = Vec::new();
        while cursor.next(access, &raw mut out).unwrap() {
            found.push(out);
        }
        assert_eq!(w.names(&found), "b,far");
        let (locals, result) = foreach(access, w.req, "Engine.Actor", "AllActors", false, |code, p| {
            object_const(code, actor_class);
            local(code, p[0]);
            code.push(0x21);
            code.extend(tag.to_le_bytes());
        });
        result.unwrap();
        assert_eq!(locals.last, *found.last().unwrap());
        let (locals, result) = foreach(access, w.req, "Engine.Actor", "AllActors", true, |code, p| {
            object_const(code, actor_class);
            local(code, p[0]);
            code.push(0x21);
            code.extend(tag.to_le_bytes());
        });
        result.unwrap();
        assert_eq!(locals.last, found[0]);
    }
    owner.shutdown().unwrap();
    std::fs::write(root.join("report.txt"), "data_profile=data-none\nall_actors_cursor_equals_foreach=ok\n")
        .unwrap();
}

#[test]
fn timer_collision_size_and_fast_trace_agree_between_callers() {
    let (owner, root) = fixture_owner("s3-actor-scalars");
    let access = owner.access();
    unsafe {
        let w = world(access);
        let receiver = w.req;
        let object = receiver.cast::<UObject>();
        let step = |name: &str, code: Vec<u8>, result: *mut c_void| {
            let function = declared::new_caller(access, object);
            declared::step_native(
                access,
                function,
                object,
                "Engine.Actor",
                name,
                &code,
                ptr::null_mut(),
                result,
            )
        };

        // SetTimer: counter reset, rate and loop bit from the arguments; both callers.
        (*receiver).timer_counter = 7.;
        let mut code = Vec::new();
        float_const(&mut code, 2.5);
        code.push(0x27);
        step("SetTimer", code, ptr::null_mut()).unwrap();
        assert_eq!(
            ((*receiver).timer_counter, (*receiver).timer_rate, (*receiver).b_timer_loop()),
            (0., 2.5, true)
        );
        (*receiver).timer_counter = 7.;
        let mut code = Vec::new();
        float_const(&mut code, 1.25);
        code.push(0x28);
        step("SetTimer", code, ptr::null_mut()).unwrap();
        assert_eq!(
            ((*receiver).timer_counter, (*receiver).timer_rate, (*receiver).b_timer_loop()),
            (0., 1.25, false)
        );
        (*receiver).timer_counter = 7.;
        declared::compiled(
            access,
            receiver.cast(),
            "Engine.Actor",
            "SetTimer",
            &[true, true],
            &[],
            |call| {
                call.set_float(CallValue::Argument(0), 0, 4.).unwrap();
                call.set_boolean(CallValue::Argument(1), 0, true).unwrap();
            },
            |_| (),
        )
        .unwrap();
        assert_eq!(
            ((*receiver).timer_counter, (*receiver).timer_rate, (*receiver).b_timer_loop()),
            (0., 4., true)
        );
        (*receiver).timer_counter = 7.;
        declared::compiled(
            access,
            receiver.cast(),
            "Engine.Actor",
            "SetTimer",
            &[true, true],
            &[],
            |call| {
                call.set_float(CallValue::Argument(0), 0, 0.).unwrap();
                call.set_boolean(CallValue::Argument(1), 0, false).unwrap();
            },
            |_| (),
        )
        .unwrap();
        assert_eq!(
            ((*receiver).timer_counter, (*receiver).timer_rate, (*receiver).b_timer_loop()),
            (0., 0., false),
            "explicit zero rate is a supplied value"
        );

        // SetCollisionSize: explicit width, then an omitted width keeping the receiver's CollisionWidth.
        (*receiver).collision_width = 5.;
        let mut result = u32::MAX;
        let mut code = Vec::new();
        float_const(&mut code, 30.);
        float_const(&mut code, 60.);
        float_const(&mut code, 12.);
        step("SetCollisionSize", code, (&raw mut result).cast()).unwrap();
        assert_eq!(result, 1);
        assert_eq!(
            ((*receiver).collision_radius, (*receiver).collision_height, (*receiver).collision_width),
            (30., 60., 12.)
        );
        let mut result = u32::MAX;
        let mut code = Vec::new();
        float_const(&mut code, 31.);
        float_const(&mut code, 61.);
        code.push(0x0b);
        step("SetCollisionSize", code, (&raw mut result).cast()).unwrap();
        assert_eq!(result, 1);
        assert_eq!(
            ((*receiver).collision_radius, (*receiver).collision_height, (*receiver).collision_width),
            (31., 61., 12.),
            "omitted NewWidth is the current CollisionWidth"
        );
        let compiled = declared::compiled(
            access,
            receiver.cast(),
            "Engine.Actor",
            "SetCollisionSize",
            &[true, true, false],
            &[],
            |call| {
                call.set_float(CallValue::Argument(0), 0, 32.).unwrap();
                call.set_float(CallValue::Argument(1), 0, 62.).unwrap();
            },
            |call| call.boolean(CallValue::Return, 0).unwrap(),
        )
        .unwrap();
        assert!(compiled);
        assert_eq!(
            ((*receiver).collision_radius, (*receiver).collision_height, (*receiver).collision_width),
            (32., 62., 12.)
        );
        declared::compiled(
            access,
            receiver.cast(),
            "Engine.Actor",
            "SetCollisionSize",
            &[true, true, true],
            &[],
            |call| {
                call.set_float(CallValue::Argument(0), 0, 33.).unwrap();
                call.set_float(CallValue::Argument(1), 0, 63.).unwrap();
                call.set_float(CallValue::Argument(2), 0, 0.).unwrap();
            },
            |_| (),
        )
        .unwrap();
        assert_eq!(
            ((*receiver).collision_radius, (*receiver).collision_height, (*receiver).collision_width),
            (33., 63., 0.),
            "explicit zero width is a supplied value"
        );

        // FastTrace: the empty canonical Level model is clear, with an explicit or omitted start.
        let mut explicit = u32::MAX;
        let mut code = Vec::new();
        vector_const(&mut code, at(500.));
        vector_const(&mut code, at(100.));
        step("FastTrace", code, (&raw mut explicit).cast()).unwrap();
        let mut omitted = u32::MAX;
        let mut code = Vec::new();
        vector_const(&mut code, at(500.));
        code.push(0x0b);
        step("FastTrace", code, (&raw mut omitted).cast()).unwrap();
        assert_eq!(
            (explicit, omitted),
            (1, 1),
            "an empty canonical Level model leaves the line clear (UBOOL word)"
        );
        let direct = true;
        for presence in [[true, true], [true, false]] {
            let clear = declared::compiled(
                access,
                receiver.cast(),
                "Engine.Actor",
                "FastTrace",
                &presence,
                &[],
                |call| {
                    call.set_vector(CallValue::Argument(0), 0, at(500.)).unwrap();
                    if presence[1] {
                        call.set_vector(CallValue::Argument(1), 0, at(100.)).unwrap();
                    }
                },
                |call| call.boolean(CallValue::Return, 0).unwrap(),
            )
            .unwrap();
            assert_eq!(clear, direct, "compiled FastTrace presence {presence:?}");
        }
    }
    owner.shutdown().unwrap();
    std::fs::write(root.join("report.txt"), "data_profile=data-none\nset_timer_both_callers=ok\nset_collision_size_default_width_both_callers=ok\nfast_trace_both_callers=ok\n").unwrap();
}

#[test]
fn trace_and_collision_iterators_agree_between_callers() {
    let (owner, root) = fixture_owner("s3-trace");
    let access = owner.access();
    unsafe {
        let w = world(access);
        for actor in [w.a, w.b, w.c, w.far] {
            (*actor).set_b_collide_actors(true);
            (*actor).collision_radius = 10.;
            (*actor).collision_height = 10.;
        }
        (*w.b).set_b_hidden(true);
        hp2_engine::level_owner::set_actor_collision(access, w.level, true).unwrap();
        let receiver = w.req;

        // Trace: bridge and compiled caller against the public owner call.
        let end = at(140.);
        let mut oracle: hp2_abi::engine::generated::FCheckResult = std::mem::zeroed();
        oracle.time = 1.0;
        hp2_engine::level_trace_owner::single_line_check(
            access,
            w.level,
            &mut oracle,
            receiver,
            end,
            at(100.),
            hp2_engine::levact::TRACE_ALL_COLLIDING,
            V0,
            0,
        )
        .unwrap();
        for trace_actors in [true, false] {
            let flags = if trace_actors {
                hp2_engine::levact::TRACE_ALL_COLLIDING
            } else {
                hp2_engine::levact::TRACE_LEVEL | hp2_engine::levact::TRACE_MOVERS
            };
            let mut expected: hp2_abi::engine::generated::FCheckResult = std::mem::zeroed();
            expected.time = 1.0;
            hp2_engine::level_trace_owner::single_line_check(
                access,
                w.level,
                &mut expected,
                receiver,
                end,
                at(100.),
                flags,
                V0,
                0,
            )
            .unwrap();

            let function = declared::new_caller(access, receiver.cast());
            let mut locals = [0_u8; 24];
            let mut properties = [0_i32; 2];
            for (slot, name) in ["HitLocation", "HitNormal"].into_iter().enumerate() {
                let property = access
                    .construct_object(
                        access.native_class("Core.FloatProperty").unwrap(),
                        function.cast(),
                        access.intern_str(name, FindName::Add).unwrap(),
                        0,
                        ptr::null_mut(),
                    )
                    .unwrap()
                    .cast::<UProperty>();
                (*property).offset = (slot * 12) as i32;
                (*property).element_size = 12;
                (*property).array_dim = 1;
                properties[slot] = (*property.cast::<UObject>()).index;
            }
            let mut code = Vec::new();
            local(&mut code, properties[0]);
            local(&mut code, properties[1]);
            vector_const(&mut code, end);
            vector_const(&mut code, at(100.));
            code.push(if trace_actors { 0x27 } else { 0x28 });
            code.push(0x0b);
            let mut hit = ptr::null_mut::<AActor>();
            declared::step_native(
                access,
                function,
                receiver.cast(),
                "Engine.Actor",
                "Trace",
                &code,
                locals.as_mut_ptr().cast(),
                (&raw mut hit).cast(),
            )
            .unwrap();
            let (location, normal) = (
                locals.as_ptr().cast::<FVector>().read_unaligned(),
                locals.as_ptr().add(12).cast::<FVector>().read_unaligned(),
            );
            assert_eq!(
                hit,
                expected.actor.cast::<AActor>(),
                "bridge Trace hit actor (bTraceActors={trace_actors})"
            );
            assert_eq!(
                (location, normal),
                (expected.location, expected.normal),
                "bridge Trace out vectors (bTraceActors={trace_actors})"
            );

            let mut out_location = FVector { x: -1., y: -1., z: -1. };
            let mut out_normal = FVector { x: -2., y: -2., z: -2. };
            let destinations = [
                OutDestination {
                    argument: 0,
                    storage: hp2_core::script_call::CallStorage {
                        address: (&raw mut out_location).cast(),
                        len: 12,
                    },
                    bit_mask: 0,
                },
                OutDestination {
                    argument: 1,
                    storage: hp2_core::script_call::CallStorage {
                        address: (&raw mut out_normal).cast(),
                        len: 12,
                    },
                    bit_mask: 0,
                },
            ];
            let compiled_hit = declared::compiled(
                access,
                receiver.cast(),
                "Engine.Actor",
                "Trace",
                &[true, true, true, true, true, false],
                &destinations,
                |call| {
                    call.set_vector(CallValue::Argument(2), 0, end).unwrap();
                    call.set_vector(CallValue::Argument(3), 0, at(100.)).unwrap();
                    call.set_boolean(CallValue::Argument(4), 0, trace_actors).unwrap();
                },
                |call| call.object(CallValue::Return, 0).unwrap(),
            )
            .unwrap();
            assert_eq!(
                compiled_hit,
                expected.actor.cast::<UObject>(),
                "compiled Trace hit actor (bTraceActors={trace_actors})"
            );
            assert_eq!(
                (out_location, out_normal),
                (expected.location, expected.normal),
                "compiled Trace out destinations"
            );
        }
        assert!(
            !oracle.actor.is_null(),
            "the line from req (100) to 140 hits a colliding actor when traced with actors"
        );

        // TraceActors: bridge versus cursor hit order along the same line.
        let actor_class = access.native_class("Engine.Actor").unwrap().cast::<UObject>();
        let mut cursor =
            TraceActorsCursor::begin(access, ptr::NonNull::new(receiver).unwrap(), end, at(100.), V0)
                .unwrap();
        let (mut actor, mut location, mut normal) = (ptr::null_mut::<c_void>(), V0, V0);
        let mut hits = Vec::new();
        while cursor.next(&raw mut actor, &raw mut location, &raw mut normal).unwrap() {
            hits.push((actor, location, normal));
        }
        cursor.finish(access);
        assert!(!hits.is_empty(), "TraceActors sees the colliding actors on the line");
        let (locals, result) = foreach(access, receiver, "Engine.Actor", "TraceActors", false, |code, p| {
            object_const(code, actor_class);
            local(code, p[0]);
            local(code, p[2]);
            local(code, p[3]);
            vector_const(code, end);
            vector_const(code, at(100.));
            code.push(0x0b);
        });
        result.unwrap();
        assert_eq!(
            locals.last,
            hits.last().unwrap().0,
            "TraceActors interpreted last hit equals the cursor's"
        );
        assert_eq!(
            (locals.location, locals.normal),
            (hits.last().unwrap().1, hits.last().unwrap().2),
            "TraceActors out vectors"
        );
        // An omitted Start is the receiver's Location (100): the same chain as the explicit call above.
        let (omitted, result) = foreach(access, receiver, "Engine.Actor", "TraceActors", false, |code, p| {
            object_const(code, actor_class);
            local(code, p[0]);
            local(code, p[2]);
            local(code, p[3]);
            vector_const(code, end);
            code.push(0x0b);
            code.push(0x0b);
        });
        result.unwrap();
        assert_eq!(omitted.last, locals.last, "omitted TraceActors Start defaults to Location");

        // VisibleCollidingActors: radius hash chain; hidden actors drop with bIgnoreHidden.
        for (ignore_hidden, expected_hidden_b) in [(false, true), (true, false)] {
            let mut cursor = VisibleCollidingCursor::begin(
                access,
                ptr::NonNull::new(receiver).unwrap(),
                actor_class.cast(),
                50.,
                at(100.),
                ignore_hidden,
            )
            .unwrap();
            let mut out: *mut c_void = ptr::null_mut();
            let mut found = Vec::new();
            while cursor.next(access, &raw mut out).unwrap() {
                found.push(out);
            }
            cursor.finish(access);
            assert_eq!(
                found.contains(&w.b.cast::<c_void>()),
                expected_hidden_b,
                "hidden b with bIgnoreHidden={ignore_hidden}: {}",
                w.names(&found)
            );
            assert!(!found.contains(&w.far.cast::<c_void>()), "far is outside the radius");
            let (locals, result) =
                foreach(access, receiver, "Engine.Actor", "VisibleCollidingActors", false, |code, p| {
                    object_const(code, actor_class);
                    local(code, p[0]);
                    float_const(code, 50.);
                    vector_const(code, at(100.));
                    code.push(if ignore_hidden { 0x27 } else { 0x28 });
                });
            result.unwrap();
            assert_eq!(
                locals.last,
                found.last().copied().unwrap_or(ptr::null_mut()),
                "VisibleColliding interpreted last (bIgnoreHidden={ignore_hidden})"
            );
            // An omitted Loc is the receiver's Location.
            let (omitted, result) =
                foreach(access, receiver, "Engine.Actor", "VisibleCollidingActors", false, |code, p| {
                    object_const(code, actor_class);
                    local(code, p[0]);
                    float_const(code, 50.);
                    code.push(0x0b);
                    code.push(if ignore_hidden { 0x27 } else { 0x28 });
                });
            result.unwrap();
            assert_eq!(omitted.last, locals.last, "omitted VisibleColliding Loc defaults to Location");
        }
        hp2_engine::level_owner::set_actor_collision(access, w.level, false).unwrap();
        access.scratch_memory().tick().unwrap();
    }
    owner.shutdown().unwrap();
    std::fs::write(root.join("report.txt"), "data_profile=data-none\ntrace_both_callers_against_owner=ok\ntrace_actors_cursor_equals_foreach=ok\nvisible_colliding_cursor_equals_foreach=ok\nomitted_location_defaults=ok\n").unwrap();
}

unsafe fn rotation(actor: *mut AActor) -> (i32, i32, i32) {
    unsafe { ((*actor).rotation.pitch, (*actor).rotation.yaw, (*actor).rotation.roll) }
}

#[test]
fn spawn_defaults_to_receiver_location_for_both_callers() {
    let (owner, root) = fixture_owner("s3-spawn");
    let access = owner.access();
    unsafe {
        let w = world(access);
        let class = access.native_class("Engine.Actor").unwrap();
        (*(*class).defaults.data.cast::<AActor>()).role = 4;
        (*w.req).rotation.pitch = 11;
        (*w.req).rotation.yaw = 22;
        (*w.req).rotation.roll = 33;
        let tag = access.intern_str("S3Spawn", FindName::Add).unwrap();
        let receiver = w.req;

        // Bridge: omitted location and rotation take the receiver's, after the earlier arguments.
        let function = declared::new_caller(access, receiver.cast());
        let mut code = Vec::new();
        object_const(&mut code, class.cast());
        object_const(&mut code, ptr::null_mut());
        code.push(0x21);
        code.extend(tag.to_le_bytes());
        code.push(0x0b);
        code.push(0x0b);
        let mut spawned = ptr::null_mut::<AActor>();
        declared::step_native(
            access,
            function,
            receiver.cast(),
            "Engine.Actor",
            "Spawn",
            &code,
            ptr::null_mut(),
            (&raw mut spawned).cast(),
        )
        .unwrap();
        assert!(!spawned.is_null());
        assert_eq!((*spawned).location, (*receiver).location, "bridge Spawn location default");
        assert_eq!(rotation(spawned), rotation(receiver), "bridge Spawn rotation default");
        assert_eq!(i32::from_ne_bytes((*spawned).tag), tag, "bridge Spawn assigns the tag after spawning");

        // Compiled: same defaults for omitted optionals, explicit values otherwise.
        let compiled = declared::compiled(
            access,
            receiver.cast(),
            "Engine.Actor",
            "Spawn",
            &[true, false, true, false, false],
            &[],
            |call| {
                call.set_object(CallValue::Argument(0), 0, class.cast()).unwrap();
                call.set_name(CallValue::Argument(2), 0, tag.to_ne_bytes()).unwrap();
            },
            |call| call.object(CallValue::Return, 0).unwrap(),
        )
        .unwrap()
        .cast::<AActor>();
        assert!(!compiled.is_null() && compiled != spawned);
        assert_eq!((*compiled).location, (*receiver).location, "compiled Spawn location default");
        assert_eq!(rotation(compiled), rotation(receiver), "compiled Spawn rotation default");
        assert_eq!(i32::from_ne_bytes((*compiled).tag), tag);
        let explicit = declared::compiled(
            access,
            receiver.cast(),
            "Engine.Actor",
            "Spawn",
            &[true, false, false, true, true],
            &[],
            |call| {
                call.set_object(CallValue::Argument(0), 0, class.cast()).unwrap();
                call.set_vector(CallValue::Argument(3), 0, at(7.)).unwrap();
                call.value_address(CallValue::Argument(4), 0).unwrap().address.write_bytes(0, 12);
            },
            |call| call.object(CallValue::Return, 0).unwrap(),
        )
        .unwrap()
        .cast::<AActor>();
        assert_eq!((*explicit).location, at(7.), "explicit location replaces the receiver default");
        assert_eq!(rotation(explicit), (0, 0, 0), "explicit zero rotation is a supplied value");
    }
    owner.shutdown().unwrap();
    std::fs::write(
        root.join("report.txt"),
        "data_profile=data-none\nspawn_receiver_defaults_and_tag_both_callers=ok\n",
    )
    .unwrap();
}

#[test]
fn ownership_location_destroy_physics_and_color_agree_between_callers() {
    use hp2_abi::FColor;
    let (owner, root) = fixture_owner("s3-actor-state");
    let access = owner.access();
    unsafe {
        let w = world(access);
        let object = w.req.cast::<UObject>();
        let step =
            |name: &str, locals: *mut c_void, code: Vec<u8>, result: *mut c_void, receiver: *mut UObject| {
                let function = declared::new_caller(access, receiver);
                declared::step_native(access, function, receiver, "Engine.Actor", name, &code, locals, result)
            };

        // SetOwner through the bridge and a compiled call; the canonical owner policy runs once per call.
        let mut code = Vec::new();
        object_const(&mut code, w.b.cast());
        step("SetOwner", ptr::null_mut(), code, ptr::null_mut(), w.c.cast()).unwrap();
        assert_eq!({ (*w.c).owner }, w.b.cast(), "bridge SetOwner");
        declared::compiled(
            access,
            w.c.cast(),
            "Engine.Actor",
            "SetOwner",
            &[true],
            &[],
            |call| {
                call.set_object(CallValue::Argument(0), 0, w.req.cast()).unwrap();
            },
            |_| (),
        )
        .unwrap();
        assert_eq!({ (*w.c).owner }, w.req.cast(), "compiled SetOwner");

        // SetLocation: the canonical far move publishes the location and returns true for a movable actor.
        (*w.req).set_b_static(false);
        (*w.req).set_b_movable(true);
        let mut result = u32::MAX;
        let mut code = Vec::new();
        vector_const(&mut code, at(333.));
        step("SetLocation", ptr::null_mut(), code, (&raw mut result).cast(), object).unwrap();
        assert_eq!((result, (*w.req).location), (1, at(333.)), "bridge SetLocation");
        let moved = declared::compiled(
            access,
            object,
            "Engine.Actor",
            "SetLocation",
            &[true],
            &[],
            |call| {
                call.set_vector(CallValue::Argument(0), 0, at(444.)).unwrap();
            },
            |call| call.boolean(CallValue::Return, 0).unwrap(),
        )
        .unwrap();
        assert_eq!((moved, (*w.req).location), (true, at(444.)), "compiled SetLocation");
        (*w.req).location = at(100.);

        // SetPhysics: one byte argument, both callers.
        let mut code = Vec::new();
        code.extend([0x24, 4]);
        step("SetPhysics", ptr::null_mut(), code, ptr::null_mut(), w.far.cast()).unwrap();
        assert_eq!((*w.far).physics, 4, "bridge SetPhysics");
        declared::compiled(
            access,
            w.far.cast(),
            "Engine.Actor",
            "SetPhysics",
            &[true],
            &[],
            |call| {
                call.set_byte(CallValue::Argument(0), 0, 2).unwrap();
            },
            |_| (),
        )
        .unwrap();
        assert_eq!((*w.far).physics, 2, "compiled SetPhysics");

        // Color operators: pure kernels, bridge (locals as lvalues) and compiled against the public kernel.
        let (a, b) = (FColor { r: 200, g: 100, b: 10, a: 255 }, FColor { r: 100, g: 150, b: 20, a: 5 });
        let function = declared::new_caller(access, object);
        let mut properties = [0_i32; 2];
        for (slot, name) in ["A", "B"].into_iter().enumerate() {
            let property = access
                .construct_object(
                    access.native_class("Core.FloatProperty").unwrap(),
                    function.cast(),
                    access.intern_str(name, FindName::Add).unwrap(),
                    0,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*property).offset = (slot * 4) as i32;
            (*property).element_size = 4;
            (*property).array_dim = 1;
            properties[slot] = (*property.cast::<UObject>()).index;
        }
        let mut locals = [a, b];
        for (name, expected) in [
            ("Add_ColorColor", hp2_engine::actor_color::add_color_color(a, b)),
            ("Subtract_ColorColor", hp2_engine::actor_color::subtract_color_color(a, b)),
        ] {
            let mut code = Vec::new();
            local(&mut code, properties[0]);
            local(&mut code, properties[1]);
            let mut result = FColor { r: 0, g: 0, b: 0, a: 0 };
            declared::step_native(
                access,
                function,
                object,
                "Engine.Actor",
                name,
                &code,
                locals.as_mut_ptr().cast(),
                (&raw mut result).cast(),
            )
            .unwrap();
            assert_eq!(color_bytes(result), color_bytes(expected), "bridge {name}");
            let compiled = declared::compiled(
                access,
                object,
                "Engine.Actor",
                name,
                &[true, true],
                &[],
                |call| {
                    for (slot, value) in [a, b].into_iter().enumerate() {
                        call.value_address(CallValue::Argument(slot), 0)
                            .unwrap()
                            .address
                            .cast::<FColor>()
                            .write_unaligned(value);
                    }
                },
                |call| {
                    call.value_address(CallValue::Return, 0)
                        .unwrap()
                        .address
                        .cast::<FColor>()
                        .read_unaligned()
                },
            )
            .unwrap();
            assert_eq!(color_bytes(compiled), color_bytes(expected), "compiled {name}");
        }
        let mut code = Vec::new();
        local(&mut code, properties[0]);
        float_const(&mut code, 0.5);
        let mut result = FColor { r: 0, g: 0, b: 0, a: 0 };
        declared::step_native(
            access,
            function,
            object,
            "Engine.Actor",
            "Multiply_ColorFloat",
            &code,
            locals.as_mut_ptr().cast(),
            (&raw mut result).cast(),
        )
        .unwrap();
        assert_eq!(
            color_bytes(result),
            color_bytes(hp2_engine::actor_color::multiply_color_float(a, 0.5)),
            "bridge Multiply_ColorFloat"
        );
        let mut code = Vec::new();
        float_const(&mut code, 0.5);
        local(&mut code, properties[1]);
        let mut result = FColor { r: 0, g: 0, b: 0, a: 0 };
        declared::step_native(
            access,
            function,
            object,
            "Engine.Actor",
            "Multiply_FloatColor",
            &code,
            locals.as_mut_ptr().cast(),
            (&raw mut result).cast(),
        )
        .unwrap();
        assert_eq!(
            color_bytes(result),
            color_bytes(hp2_engine::actor_color::multiply_float_color(0.5, b)),
            "bridge Multiply_FloatColor"
        );
        let compiled = declared::compiled(
            access,
            object,
            "Engine.Actor",
            "Multiply_ColorFloat",
            &[true, true],
            &[],
            |call| {
                call.value_address(CallValue::Argument(0), 0)
                    .unwrap()
                    .address
                    .cast::<FColor>()
                    .write_unaligned(a);
                call.set_float(CallValue::Argument(1), 0, 0.5).unwrap();
            },
            |call| {
                call.value_address(CallValue::Return, 0).unwrap().address.cast::<FColor>().read_unaligned()
            },
        )
        .unwrap();
        assert_eq!(
            color_bytes(compiled),
            color_bytes(hp2_engine::actor_color::multiply_color_float(a, 0.5)),
            "compiled Multiply_ColorFloat"
        );

        // Destroy: bridge and compiled each destroy their own receiver and return true (authority role admits it).
        (*w.a).role = 4;
        (*w.b).role = 4;
        let mut result = u32::MAX;
        step("Destroy", ptr::null_mut(), Vec::new(), (&raw mut result).cast(), w.a.cast()).unwrap();
        assert!(
            result == 1 && (*w.a).b_delete_me(),
            "bridge Destroy: result {result}, delete_me {}",
            (*w.a).b_delete_me()
        );
        let destroyed = declared::compiled(
            access,
            w.b.cast(),
            "Engine.Actor",
            "Destroy",
            &[],
            &[],
            |_| {},
            |call| call.boolean(CallValue::Return, 0).unwrap(),
        )
        .unwrap();
        assert!(destroyed && (*w.b).b_delete_me(), "compiled Destroy");
        assert!(!(*w.c).b_delete_me(), "unrelated actors stay alive");
    }
    owner.shutdown().unwrap();
    std::fs::write(root.join("report.txt"), "data_profile=data-none\nset_owner_set_location_set_physics_both_callers=ok\ncolor_operators_both_callers=ok\ndestroy_both_callers=ok\n").unwrap();
}

fn color_bytes(color: hp2_abi::FColor) -> [u8; 4] {
    [color.r, color.g, color.b, color.a]
}

fn hash(bytes: &[u8]) -> String {
    let mut context = MaybeUninit::<Sha256Context>::uninit();
    let mut digest = [0u8; 32];
    // SAFETY: init initializes the context; the checked length fits the API.
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
        sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn copy_tree(source: &std::path::Path, destination: &std::path::Path) {
    std::fs::create_dir_all(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The retail Engine.u declarations equal the authored table the data-none cases run on, every table
/// entry has exactly one backend (frame-free, including `ParticleFX.GetParticleParams` through its caller-reference table), and the
/// real retail `Actor.SetTimer`/`SetCollisionSize` run through the compiled-caller entry.
#[test]
#[ignore = "requires frozen retail data and HP2_ARTIFACT_DIR"]
fn retail_s3_declarations_match_the_authored_table_and_have_one_backend() {
    let data = PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("explicit retail data root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"))
        .join(format!("s3-actor-core-natives-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    copy_tree(&data.join("System"), &root.join("System"));
    for (name, length, expected) in [
        ("Core.u", 61684, "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
        ("Engine.u", 1470047, "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
    ] {
        let bytes = std::fs::read(root.join("System").join(name)).unwrap();
        assert_eq!(bytes.len(), length, "{name} size");
        assert_eq!(hash(&bytes), expected, "{name} frozen SHA-256");
    }
    let owner = EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .unwrap();
    let access = owner.access();
    access.set_process_mode(hp2_core::core_access::CoreProcessMode {
        is_client: true,
        is_server: true,
        is_editor: true,
        is_scriptable: true,
        lazy_load: false,
    });
    let mut report = String::from("data_profile=data-retail\n");
    unsafe {
        access.load_package(&root.join("System/Engine.u"), 1).unwrap();
        let load_class = |name: &str| {
            let class = access
                .static_load_class(
                    access.native_class("Engine.Actor").unwrap(),
                    ptr::null_mut(),
                    &name.chars().map(u32::from).chain([0]).collect::<Vec<_>>(),
                    2,
                )
                .unwrap();
            assert!(!class.is_null(), "retail {name} must load");
            class
        };
        let function_class = access.native_class("Function").unwrap();
        let mut classes = Vec::new();
        for decl in declared::DECLARATIONS.iter() {
            if !classes.contains(&decl.class) {
                load_class(decl.class);
                classes.push(decl.class);
            }
        }
        for decl in declared::DECLARATIONS.iter() {
            let class = access.native_class(decl.class).unwrap_or_else(|_| load_class(decl.class).cast());
            let function = access
                .find_field(
                    class.cast(),
                    access.intern_str(decl.name, FindName::Find).unwrap(),
                    function_class,
                )
                .cast::<UFunction>();
            assert!(!function.is_null(), "retail {}.{} must exist", decl.class, decl.name);
            let at = format!("{}.{}", decl.class, decl.name);
            assert_eq!(
                ((*function).i_native, (*function).function_flags),
                (decl.index, decl.flags),
                "{at} native index/flags"
            );
            assert_eq!(
                (
                    (*function).parms_size as i32,
                    (*function).num_parms as i32,
                    (*function).return_value_offset
                ),
                (decl.parms_size, decl.num_parms, decl.return_offset),
                "{at} layout"
            );
            assert_eq!((*function.cast::<UStruct>()).properties_size, decl.size, "{at} frame size");
            let mut found = 0;
            let mut field =
                (*function.cast::<UStruct>()).children.cast::<hp2_abi::engine::generated::UField>();
            while !field.is_null() {
                let property = field.cast::<UProperty>();
                let full = access.object_full_name(property.cast()).unwrap();
                let full = full
                    .iter()
                    .copied()
                    .take_while(|&unit| unit != 0)
                    .map(|unit| char::from_u32(unit).unwrap())
                    .collect::<String>();
                let prop = decl
                    .props
                    .iter()
                    .find(|prop| full.rsplit('.').next() == Some(prop.name))
                    .unwrap_or_else(|| panic!("{at}: unexpected retail property"));
                assert_eq!(
                    (
                        (*property).offset,
                        (*property).element_size,
                        (*property).array_dim,
                        (*property).property_flags
                    ),
                    (prop.offset, prop.size, prop.dim, prop.flags),
                    "{at}.{} layout",
                    prop.name
                );
                assert!(
                    (*property.cast::<UObject>()).class == access.native_class(prop.kind).unwrap().cast(),
                    "{at}.{} kind {}",
                    prop.name,
                    prop.kind
                );
                if prop.kind == "Core.BoolProperty" {
                    assert_eq!(
                        (*property.cast::<hp2_abi::engine::generated::UBoolProperty>()).bit_mask,
                        prop.mask,
                        "{at}.{} bit mask",
                        prop.name
                    );
                }
                found += 1;
                field = (*field).next.cast();
            }
            assert_eq!(found, decl.props.len(), "{at} property count");

            // One backend per native.
            let free = hp2_engine::engine_vm_native::ENGINE_FRAME_FREE_CATALOGS
                .iter()
                .flat_map(|catalog| catalog.iter())
                .filter(|spec| spec.class_name == decl.class && spec.function_name == decl.name)
                .count();
            {
                assert_eq!(free, 1, "{at} has exactly one frame-free backend");
                let spec = hp2_engine::engine_vm_native::ENGINE_FRAME_FREE_CATALOGS
                    .iter()
                    .flat_map(|catalog| catalog.iter())
                    .find(|spec| spec.class_name == decl.class && spec.function_name == decl.name)
                    .unwrap();
                assert!(
                    access.effective_frame_free_native_is(decl.index, spec) || decl.index == 0,
                    "{at} resolves to its frame-free spec"
                );
                report.push_str(&format!("{at}: frame-free index {} props {found}\n", decl.index));
            }
        }

        // The real retail Actor.SetTimer and SetCollisionSize through the compiled-caller entry.
        // Engine.Actor is abstract in retail: its concrete Scout subclass is the receiver.
        load_class("Engine.Scout");
        let actor = construct(access, "Engine.Scout", access.transient_package()).cast::<AActor>();
        let object = actor.cast::<UObject>();
        let actor_class = access.native_class("Engine.Actor").unwrap();
        let find = |name: &str| {
            access
                .find_field(
                    actor_class.cast(),
                    access.intern_str(name, FindName::Find).unwrap(),
                    function_class,
                )
                .cast::<UFunction>()
        };
        let run = |function: *mut UFunction, presence: &[bool], fill: &dyn Fn(&mut NativeCall<'_>)| {
            let signature = access.reflected_script_signature(function).unwrap();
            let mut storage = [0_u128; 4];
            let mut call = NativeCall::new(
                signature,
                CallStorage { address: storage.as_mut_ptr().cast(), len: size_of_val(&storage) },
                None,
                presence,
                &[],
            )
            .unwrap();
            call.set_caller(NativeCaller { object, node: function.cast(), offset: 0 });
            fill(&mut call);
            access.execute_script_function(object, function, &mut call).unwrap();
        };
        (*actor).timer_counter = 7.;
        run(find("SetTimer"), &[true, true], &|call| {
            call.set_float(CallValue::Argument(0), 0, 2.5).unwrap();
            call.set_boolean(CallValue::Argument(1), 0, true).unwrap();
        });
        assert_eq!(
            ((*actor).timer_counter, (*actor).timer_rate, (*actor).b_timer_loop()),
            (0., 2.5, true),
            "retail SetTimer"
        );
        (*actor).collision_radius = 11.;
        (*actor).collision_height = 12.;
        (*actor).collision_width = 13.;
        run(find("SetCollisionSize"), &[true, true, false], &|call| {
            call.set_float(CallValue::Argument(0), 0, 21.).unwrap();
            call.set_float(CallValue::Argument(1), 0, 22.).unwrap();
        });
        assert_eq!(
            ((*actor).collision_radius, (*actor).collision_height, (*actor).collision_width),
            (21., 22., 13.),
            "retail SetCollisionSize keeps the omitted width default"
        );
        report.push_str("retail SetTimer/SetCollisionSize compiled caller: ok\n");

        // Retail ParticleFX.GetParticleParams: `Params` is a by-value parameter (flags 0x80) written through the caller's
        // variable. A fresh ParticleFX has no particle list: the id is absent, the packed bool return is false, and the
        // caller's variable keeps its exact bits (the original "preserve the output when absent" semantics) through
        // the reference destination of a compiled caller.
        load_class("Engine.ParticleFX");
        let fx = construct(access, "Engine.ParticleFX", access.transient_package());
        let fx_class = access.native_class("Engine.ParticleFX").unwrap();
        let get = access
            .find_field(
                fx_class.cast(),
                access.intern_str("GetParticleParams", FindName::Find).unwrap(),
                function_class,
            )
            .cast::<UFunction>();
        let signature = access.reflected_script_signature(get).unwrap();
        let sentinel = [0x5a5a_5a5a_u32; 13];
        let mut variable = sentinel;
        let mut storage = [0_u32; 16];
        storage[1..14].copy_from_slice(&variable);
        storage[14] = 0xffff_ffff;
        let destinations = [OutDestination {
            argument: 1,
            storage: CallStorage { address: variable.as_mut_ptr().cast(), len: 52 },
            bit_mask: 0,
        }];
        {
            let mut call = NativeCall::new_with_references(
                signature,
                CallStorage { address: storage.as_mut_ptr().cast(), len: 64 },
                None,
                &[true, true],
                &destinations,
                0b10,
            )
            .unwrap();
            call.set_caller(NativeCaller { object: fx, node: get.cast(), offset: 0 });
            access.execute_script_function(fx, get, &mut call).unwrap();
        }
        assert_eq!(
            storage[14], 0xffff_fffe,
            "absent id: the packed bool return clears only its own bit when the return lives in the parameter block"
        );
        assert_eq!(variable, sentinel, "absent id keeps the caller's variable bits");
        report.push_str("retail GetParticleParams compiled caller with reference destination: ok\n");
    }
    std::fs::write(root.join("report.txt"), report).unwrap();
}
