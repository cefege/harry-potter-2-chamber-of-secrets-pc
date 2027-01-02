//! Instrumented synthetic compiled body; this is not retail body acceptance.
use super::*;
use hp2_core::core_access::{DebugCall, ScriptDebugger};
use std::rc::Rc;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn enabled() -> bool {
    ENABLED.get()
}
pub(super) fn body_continued() {
    LOG.with(|log| log.borrow_mut().push("body"));
}

struct Debugger {
    object: *mut UObject,
    function: *mut UFunction,
    child: *mut UFunction,
    fail: bool,
    replacement: bool,
}
impl Drop for Debugger {
    fn drop(&mut self) {
        LOG.with(|log| {
            log.borrow_mut().push(if self.replacement { "replacement-drop" } else { "original-drop" })
        });
    }
}
impl ScriptDebugger for Debugger {
    unsafe fn debug_info(
        &self,
        access: CoreAccess<'_>,
        call: DebugCall<'_>,
        text: &[u32],
        line: i32,
        input: i32,
    ) -> RuntimeResult<()> {
        assert_eq!(call.object, self.object);
        assert_eq!(call.node, self.function.cast());
        assert_eq!((text, line, input), (&[65, 66][..], 17, 23));
        let parameters = call.parameters.expect("function parameters");
        assert_eq!(parameters.len(), 12);
        assert!(parameters.address(10, 4).is_none());
        // SAFETY: the fixture supplies initialized i32 slots, and no reference is retained across reentry.
        assert_eq!(unsafe { parameters.address(0, 4).unwrap().cast::<i32>().read_unaligned() }, 7);
        LOG.with(|log| log.borrow_mut().push("debug"));
        if !self.replacement {
            access.set_debugger(Some(Rc::new(Debugger { replacement: true, ..*self })));
            LOG.with(|log| log.borrow_mut().push("replaced"));
            let mut parameters = 0_i32;
            let mut result = -1_i32;
            // SAFETY: the child is a live fixture function and both slots survive the nested event.
            unsafe {
                access.execute_event(
                    self.object,
                    self.child,
                    (&raw mut parameters).cast(),
                    (&raw mut result).cast(),
                )?;
            }
            assert_eq!(result, 37);
            LOG.with(|log| log.borrow_mut().push("reentered"));
        }
        if self.fail {
            return Err(RuntimeError::new("fixture debugger failure"));
        }
        Ok(())
    }
}

unsafe fn scope(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    LOG.with(|log| {
        log.borrow_mut().push(match phase {
            ScriptScopePhase::Enter => "enter",
            ScriptScopePhase::Exit { .. } => "exit",
        })
    });
    Ok(())
}

struct MetadataDebugger {
    object: *mut UObject,
    node: *mut UStruct,
}
impl ScriptDebugger for MetadataDebugger {
    unsafe fn debug_info(
        &self,
        _: CoreAccess<'_>,
        call: DebugCall<'_>,
        text: &[u32],
        line: i32,
        input: i32,
    ) -> RuntimeResult<()> {
        assert_eq!(call.object, self.object);
        assert_eq!(call.node, self.node);
        assert!(call.parameters.is_none(), "state/class nodes must not be read as UFunction");
        assert_eq!((text, line, input), (&[77, 69, 84, 65][..], 99, -1));
        Ok(())
    }
}

fn exercise_metadata_nodes(access: CoreAccess<'_>, object: *mut UObject) {
    // SAFETY: Core metadata is initialized and the state belongs to the fixture owner.
    let state = unsafe {
        access
            .construct_object(
                access.native_class("State").unwrap(),
                access.transient_package(),
                access.intern_str("DebuggerMetadataState", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UStruct>();
    let mut code = vec![hp2_core::expression_archive::token::DEBUG_INFO];
    code.extend(100_i32.to_le_bytes());
    code.extend(99_i32.to_le_bytes());
    code.extend((-1_i32).to_le_bytes());
    code.extend(*b"META\0");
    for node in [state, access.native_class("Object").unwrap().cast::<UStruct>()] {
        access.set_debugger(Some(Rc::new(MetadataDebugger { object, node })));
        let mut frame = generated::FFrame {
            node: node.cast(),
            object: object.cast(),
            code: code.as_mut_ptr(),
            locals: ptr::null_mut(),
            parent: ptr::null_mut(),
        };
        // SAFETY: the native-host thunk, canonical state/class node and object remain live
        // for this synchronous single step. Neither node has function parameter storage.
        unsafe {
            access.execute_script_frame_step(&raw mut frame, ptr::null_mut()).unwrap();
        }
        assert_eq!(frame.code, unsafe { code.as_mut_ptr().add(code.len()) });
        access.set_debugger(None);
    }
}
pub(super) fn exercise(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    child: *mut UFunction,
    signature: ScriptSignature,
    compiled: bool,
) {
    let guard =
        unsafe { access.install_script_scope_observer("debugger-witness", &[function], scope).unwrap() };
    ENABLED.set(true);
    for fail in [false, true] {
        LOG.with(|log| log.borrow_mut().clear());
        access.set_debugger(Some(Rc::new(Debugger { object, function, child, fail, replacement: false })));
        let mut parameters = [7_i32, 7, 0];
        let mut result = -1_i32;
        let mut call = unsafe {
            NativeCall::new(
                &signature,
                CallStorage { address: parameters.as_mut_ptr().cast(), len: 12 },
                Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
                &[true, true],
                &[],
            )
            .unwrap()
        };
        let outcome = unsafe { access.execute_script_function(object, function, &mut call) };
        if fail {
            assert!(outcome.unwrap_err().to_string().contains("fixture debugger failure"));
            assert_eq!(result, -1);
        } else {
            outcome.unwrap();
            assert_eq!(result, 30);
        }
        let mut expected = vec!["enter", "debug", "replaced", "reentered", "original-drop"];
        if !fail && compiled {
            expected.push("body");
        }
        expected.push("exit");
        LOG.with(|log| assert_eq!(*log.borrow(), expected));
        access.set_debugger(None);
    }
    ENABLED.set(false);
    if !compiled {
        exercise_metadata_nodes(access, object);
    }
    drop(guard);
}
