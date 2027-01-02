//! Explicit synthetic native programs qualify resource ownership, not retail ports.
use super::*;
use crate::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreOptions, CoreOwner, CoreProcessMode},
    object_archive::ObjectArchive,
};
use hp2_abi::engine::generated::TArrayRaw;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy)]
enum Reentry {
    ReplaceFrame,
    ClearLabel,
    FailStatement,
}
struct Payload {
    target: *mut UObject,
    mode: Reentry,
    drops: Rc<Cell<usize>>,
}
impl Drop for Payload {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}
unsafe impl SuspendedStatePayload for Payload {
    unsafe fn serialize_references(&mut self, archive: &ObjectArchive<'_>) -> RuntimeResult<()> {
        unsafe { archive.serialize_object_slot(&mut self.target) }
    }
}
thread_local! { static FINISHED: Cell<bool> = const { Cell::new(false) }; }
const ENTRY: NativeStateContinuation = NativeStateContinuation {
    name: "fixture.active-payload.entry",
    legacy_offset: 0,
    body: reenter_and_collect,
};
const NEXT: NativeStateContinuation =
    NativeStateContinuation { name: "fixture.active-payload.next", legacy_offset: 1, body: unreachable_next };
unsafe fn unreachable_next(_: CoreAccess<'_>, _: *mut UObject, _: &StateContext) -> RuntimeResult<StateStep> {
    panic!("preempted native continuation must not execute")
}
unsafe fn reenter_and_collect(
    access: CoreAccess<'_>,
    object: *mut UObject,
    context: &StateContext,
) -> RuntimeResult<StateStep> {
    context.publish_next(&NEXT)?;
    let (target, target_index, mode) = unsafe {
        context.with_payload(|payload: &mut Payload| (payload.target, (*payload.target).index, payload.mode))
    }
    .expect("active locals");
    match mode {
        Reentry::ReplaceFrame => unsafe {
            let frame = (*object).state_frame.cast::<FStateFrame>();
            // This is the resource owner's real detach/allocate path, not an SDK mirror.
            script_state::release(frame);
            (*object).state_frame = script_state::allocate(object.cast(), (*object).class.cast()).cast();
        },
        Reentry::ClearLabel => {
            access.goto_label(object, 0)?;
        }
        Reentry::FailStatement => {}
    }
    access.collect_garbage(0, 0, &|_| Ok(()))?;
    assert_eq!(
        access.object_at(target_index),
        target,
        "active locals remain rooted after the attached payload is gone"
    );
    if matches!(mode, Reentry::FailStatement) {
        FINISHED.set(true);
        return Err(RuntimeError::new("Injected native state failure"));
    }
    assert!(!context.publish_next(&NEXT)?, "old statement cannot overwrite a reentrant cursor");
    FINISHED.set(true); // The current statement finishes even though its continuation was cancelled.
    Ok(StateStep::Continue)
}
fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
fn exercise(mode: Reentry, label: &str) {
    let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("active-state-{label}-{}", std::process::id()));
    assert!(!root.exists());
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System/Default.ini"), "").unwrap();
    std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
    let owner = unsafe {
        CoreOwner::new_for_script_fixtures(
            CoreOptions {
                content_profile: None,
                data_root: root.clone(),
                system_ini: root.join("System/Default.ini"),
                user_ini: root.join("System/DefUser.ini"),
                command_line: Vec::new(),
                output,
                log_file: None,
            },
            &[],
            None,
        )
    }
    .unwrap();
    let access = owner.access();
    access.set_process_mode(CoreProcessMode { is_scriptable: true, ..CoreProcessMode::default() });
    let drops = Rc::new(Cell::new(0));
    FINISHED.set(false);
    unsafe {
        let class = access.native_class("TextBuffer").unwrap();
        let receiver =
            access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap();
        let target =
            access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap();
        let node = access
            .construct_object(
                access.native_class("State").unwrap(),
                access.transient_package(),
                0,
                0x4000,
                ptr::null_mut(),
            )
            .unwrap();
        let script = ptr::addr_of_mut!((*node.cast::<UStruct>()).script).cast::<TArrayRaw>();
        array_storage::set(
            Hp2ArraySlots {
                data: &raw mut (*script).data,
                num: &raw mut (*script).num,
                max: &raw mut (*script).max,
            },
            2,
            1,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        // Structural Nothing/Stop bytes give this trusted fixture two bounded markers.
        (*script).data.cast::<u8>().write(0x0b);
        (*script).data.cast::<u8>().add(1).write(0x08);
        access.add_root(receiver);
        access.initialize_execution(receiver).unwrap();
        let frame = (*receiver).state_frame.cast::<FStateFrame>();
        (*frame).node = node.cast();
        (*frame).state_node = node.cast();
        (*frame).code = (*script).data.cast();
        (*script_state::execution(frame)).backend = StateBackend::Native(Some(&ENTRY));
        (*script_state::execution(frame)).payload =
            Some(Box::new(Payload { target, mode, drops: drops.clone() }));
        let target_index = (*target).index;
        let outcome = access.execute_script_state_step(frame, ptr::null_mut());
        assert!(FINISHED.get(), "the current statement's tail must finish");
        let current = (*receiver).state_frame.cast::<FStateFrame>();
        if matches!(mode, Reentry::FailStatement) {
            assert_eq!(
                outcome.unwrap_err().diagnostic(),
                "Injected native state failure".chars().map(u32::from).collect::<Vec<_>>().as_slice()
            );
            assert_eq!(current, frame);
            assert_eq!(
                (*current).code,
                (*script).data.cast::<u8>().add(1),
                "a VM Stop retry would erase the published marker"
            );
            assert_eq!(drops.get(), 0, "error retains still-current suspended locals");
            access.collect_garbage(0, 0, &|_| Ok(())).unwrap();
            assert_eq!(
                access.object_at(target_index),
                target,
                "restored locals remain collector-visible after unwind"
            );
            access.goto_label(receiver, 0).unwrap();
        } else {
            assert_eq!(outcome.unwrap(), matches!(mode, Reentry::ClearLabel));
            assert_eq!(drops.get(), 1, "cancelled active locals are released exactly once");
            assert!((*current).code.is_null(), "replacement or cleared code is not overwritten");
            if matches!(mode, Reentry::ClearLabel) {
                assert_eq!((*current).node, node.cast());
                assert_eq!((*current).state_node, node.cast());
            } else {
                assert_ne!(current, frame, "the dispatch lease retained the detached allocation");
            }
        }
        access.collect_garbage(0, 0, &|_| Ok(())).unwrap();
        assert!(
            access.object_at(target_index).is_null(),
            "finished/cancelled locals no longer retain their target"
        );
        assert_eq!(drops.get(), 1);
        access.remove_root(receiver);
    }
}
#[test]
fn script_state_active_payload_roots_across_frame_replacement() {
    exercise(Reentry::ReplaceFrame, "replacement");
}
#[test]
fn script_state_reentrant_label_finishes_statement_without_restoring_old_locals() {
    exercise(Reentry::ClearLabel, "label");
}
#[test]
fn script_state_native_error_preserves_locals_and_marker_without_vm_retry() {
    exercise(Reentry::FailStatement, "error");
}
