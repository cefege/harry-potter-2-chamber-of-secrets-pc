//! Metadata loading must not execute script, including native bootstrap callbacks.

use hp2_abi::engine::generated::{FFrame, TArrayRaw, UClass, UFunction, UObject, UStruct};
use hp2_core::core_access::{CoreAccess, CoreOptions, CoreOwner, RuntimeResult};
use hp2_core::core_class_specs::{NativeClassSpec, NativeRecordKind};
use hp2_core::name_owner::FindName;
use std::{cell::Cell, fs, path::PathBuf, ptr};

thread_local! {
    static EXPECT_DISABLED: Cell<bool> = const { Cell::new(false) };
    static EXPECT_FIXTURE: Cell<bool> = const { Cell::new(false) };
    static BOOTSTRAP_CHECKED: Cell<bool> = const { Cell::new(false) };
    static PRE_CONSUMED: Cell<bool> = const { Cell::new(false) };
}

unsafe fn consume_unproven_call(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<hp2_core::ScriptPreCallDecision> {
    PRE_CONSUMED.set(true);
    Ok(hp2_core::ScriptPreCallDecision::Consume)
}

unsafe fn inspect_during_bootstrap(
    access: CoreAccess<'_>,
    class: *mut UClass,
    object: *mut UObject,
) -> RuntimeResult<()> {
    let name = access.intern_str("BootstrapReturn", FindName::Add)?;
    // SAFETY: Core's Function class has already registered; the enclosing class
    // and default object are canonical and remain live through this callback.
    let function = unsafe {
        access.construct_object(
            access.native_class("Function")?,
            class.cast(),
            name,
            0x4000,
            ptr::null_mut(),
        )?
    }
    .cast::<UFunction>();
    let mut code = vec![0x04, 0x1d, 7, 0, 0, 0]; // Return IntConst(7).
    let native_offset = code.len();
    for axis in [10_i32, 20, 30] {
        code.extend(axis.to_le_bytes());
    }
    // SAFETY: the function owns no managed locals. This temporary script storage
    // stays live through each call and is detached before returning to Core.
    unsafe {
        (*function).function_flags = 0;
        (*function).parms_size = 0;
        (*function).return_value_offset = u16::MAX;
        (*function.cast::<UStruct>()).properties_size = 0;
        (*function.cast::<UStruct>()).properties_align = 4;
        (*function.cast::<UStruct>()).script =
            TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
    }
    let mut value = 91i32;
    struct BorrowedScript(*mut UStruct);
    impl Drop for BorrowedScript {
        fn drop(&mut self) {
            // SAFETY: the function remains canonical until bootstrap cleanup.
            // Detach even if execution returns an error or an assertion unwinds.
            unsafe {
                (*self.0).script = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            }
        }
    }
    let borrowed_script = BorrowedScript(function.cast());
    let original_mode = access.process_mode();
    let mut mode = original_mode;
    mode.is_scriptable = true;
    access.set_process_mode(mode);
    PRE_CONSUMED.set(false);
    let pre_observer = if !EXPECT_DISABLED.get() && !EXPECT_FIXTURE.get() {
        Some(unsafe {
            access.install_script_pre_observer(
                "unproven-bootstrap-consumer",
                &[function],
                consume_unproven_call,
            )?
        })
    } else {
        None
    };
    // SAFETY: this no-parameter function returns one i32 into aligned storage.
    let outcome = unsafe { access.execute_event(object, function, ptr::null_mut(), (&raw mut value).cast()) };
    access.set_process_mode(original_mode);
    let disabled = EXPECT_DISABLED.with(Cell::get);
    if disabled {
        assert!(outcome.is_err());
        assert_eq!(value, 91, "bootstrap execution must not publish a return value");
        let mut frame = FFrame {
            node: function.cast(),
            object: object.cast(),
            code: unsafe { code.as_mut_ptr().add(1) },
            locals: ptr::null_mut(),
            parent: ptr::null_mut(),
        };
        let cursor = frame.code;
        // SAFETY: a complete IntConst expression and its result are live.
        let outcome = unsafe { access.execute_script_frame_step(&raw mut frame, (&raw mut value).cast()) };
        assert!(outcome.is_err());
        assert_eq!(frame.code, cursor, "denied expression must not consume code");
        assert_eq!(value, 91);
    } else if EXPECT_FIXTURE.with(Cell::get) {
        outcome?;
        assert_eq!(value, 7, "explicit trusted fixtures preserve constructed bytecode execution");
    } else {
        assert!(outcome.is_err(), "ordinary owners must reject unproven bootstrap functions");
        assert_eq!(value, 91, "rejected bootstrap functions cannot publish a result");
    }
    assert!(!PRE_CONSUMED.get(), "source rejection must precede a consuming pre-hook");

    // The same direct native first receives a genuinely published NativeSpec
    // class as its source, then a constructed function with no package origin.
    // RotationConst is available before any package declares reflected natives.
    const ROTATION_CONST: u16 = 0x22;
    let sentinel = [91_i32; 3];
    let mut native_value = sentinel;
    let mut native_frame = FFrame {
        node: class.cast(),
        object: object.cast(),
        code: unsafe { code.as_mut_ptr().add(native_offset) },
        locals: ptr::null_mut(),
        parent: ptr::null_mut(),
    };
    let cursor = native_frame.code;
    let native_reference = unsafe {
        access.execute_vm_native_index(
            object,
            u32::from(ROTATION_CONST),
            &raw mut native_frame,
            (&raw mut native_value).cast(),
        )
    };
    if disabled {
        assert!(native_reference.is_err());
        assert_eq!(native_frame.code, cursor);
        assert_eq!(native_value, sentinel);
    } else {
        native_reference?;
        assert_eq!(native_frame.code, unsafe { cursor.add(size_of_val(&native_value)) });
        assert_eq!(native_value, [10, 20, 30]);
    }
    // Mutable Native flags and an indexed-native claim do not create origin.
    unsafe {
        (*function).function_flags = 0x400;
        (*function).i_native = ROTATION_CONST;
    }
    native_frame.node = function.cast();
    native_frame.code = cursor;
    native_value = sentinel;
    let native_outcome = unsafe {
        access.execute_vm_native_index(
            object,
            u32::from(ROTATION_CONST),
            &raw mut native_frame,
            (&raw mut native_value).cast(),
        )
    };
    if EXPECT_FIXTURE.get() {
        native_outcome?;
        assert_eq!(native_frame.code, unsafe { cursor.add(size_of_val(&native_value)) });
        assert_eq!(native_value, [10, 20, 30]);
    } else {
        assert!(native_outcome.is_err(), "direct native dispatch must authenticate its code owner");
        assert_eq!(native_frame.code, cursor, "denied native dispatch must not consume arguments");
        assert_eq!(native_value, sentinel, "denied native dispatch must not publish a result");
    }
    drop(pre_observer);
    drop(borrowed_script);
    BOOTSTRAP_CHECKED.with(|checked| checked.set(true));
    Ok(())
}

static CLASSES: &[NativeClassSpec] = &[NativeClassSpec {
    short_name: "MetadataBootstrapProbe",
    package: "Engine",
    super_name: Some("Object"),
    within: "Object",
    flags: 0,
    object_flags: 4,
    config: "System",
    guid: [0; 4],
    kind: NativeRecordKind::Object,
    layout: None,
    operations: Some(hp2_core::object_owner::ClassOps {
        static_constructor: inspect_during_bootstrap,
        ..NativeRecordKind::Object.operations()
    }),
    properties: &[],
    defaults: &[],
}];

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

#[test]
fn bootstrap_authentication_and_metadata_ban_precede_callbacks() {
    let artifact = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"));
    for (disabled, fixture) in [(false, false), (true, false), (false, true)] {
        let root = artifact.join(format!("metadata-execution-{}-{disabled}-{fixture}", std::process::id()));
        assert!(!root.exists(), "use a fresh isolated fixture directory");
        fs::create_dir_all(root.join("System")).unwrap();
        EXPECT_DISABLED.with(|expected| expected.set(disabled));
        EXPECT_FIXTURE.with(|expected| expected.set(fixture));
        BOOTSTRAP_CHECKED.with(|checked| checked.set(false));
        let options = CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/System.ini"),
            user_ini: root.join("System/User.ini"),
            command_line: Vec::new(),
            output,
            log_file: None,
        };
        // SAFETY: the immutable declarations reuse Core Object's exact layout
        // and lifecycle. The sole override borrows canonical bootstrap records.
        let owner = unsafe {
            if disabled {
                CoreOwner::with_native_classes_and_context_for_metadata(options, CLASSES, ())
            } else if fixture {
                CoreOwner::new_for_script_fixtures(options, CLASSES, Some(Box::new(())))
            } else {
                CoreOwner::with_native_classes_and_context(options, CLASSES, ())
            }
        }
        .unwrap();
        assert!(BOOTSTRAP_CHECKED.with(Cell::get));
        owner.shutdown().unwrap();
    }
}
