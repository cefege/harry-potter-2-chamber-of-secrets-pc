use super::*;
use crate::core_access::{CoreAccess, CoreOptions, CoreOwner};
use hp2_abi::engine::generated::UObject;
use std::{cell::Cell, rc::Rc};

struct Payload {
    object: *mut UObject,
    drops: Rc<Cell<usize>>,
}
impl Drop for Payload {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}
unsafe impl SuspendedStatePayload for Payload {
    unsafe fn serialize_references(&mut self, archive: &ObjectArchive<'_>) -> RuntimeResult<()> {
        unsafe { archive.serialize_object_slot(&mut self.object) }
    }
}

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
fn owner(name: &str) -> CoreOwner {
    let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("state-ownership-{name}-{}", std::process::id()));
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System/Default.ini"), "").unwrap();
    std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
    CoreOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .expect("initialize canonical Core fixture")
}

#[test]
fn script_state_payload_survives_collector_until_removed() {
    let owner = owner("collector");
    let access = owner.access();
    let class = access.native_class("TextBuffer").unwrap();
    let (receiver, target) = unsafe {
        let receiver =
            access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap();
        let target =
            access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap();
        access.add_root(receiver);
        access.initialize_execution(receiver).unwrap();
        (receiver, target)
    };
    let target_index = unsafe { (*target).index };
    let frame = unsafe { (*receiver).state_frame.cast::<FStateFrame>() };
    let drops = Rc::new(Cell::new(0));
    unsafe {
        (*execution(frame)).payload = Some(Box::new(Payload { object: target, drops: drops.clone() }));
    }
    access.collect_garbage(0, 0, &|_| Ok(())).expect("collect with payload root");
    assert_eq!(access.object_at(target_index), target, "payload is the only target root");
    unsafe {
        invalidate(frame);
    }
    assert_eq!(drops.get(), 1);
    access.collect_garbage(0, 0, &|_| Ok(())).expect("collect after suspension removal");
    assert!(access.object_at(target_index).is_null(), "removed payload no longer roots target");
    access.remove_root(receiver);
}

#[test]
fn script_state_detached_leases_release_payload_once() {
    let frame = allocate(ptr::null_mut(), ptr::null_mut());
    let drops = Rc::new(Cell::new(0));
    unsafe {
        (*execution(frame)).payload =
            Some(Box::new(Payload { object: ptr::null_mut(), drops: drops.clone() }));
        let first = lease(frame);
        let second = lease(frame);
        let epoch = (*execution(frame)).epoch;
        release(frame);
        assert!(!first.is_attached());
        assert!(!second.is_attached());
        assert_eq!((*execution(frame)).epoch, epoch + 1);
        assert_eq!(drops.get(), 1, "detachment releases payload immediately");
        drop(first);
        assert!(!second.is_attached(), "last lease still retains detached allocation");
        drop(second);
    }
    assert_eq!(drops.get(), 1, "final lease does not release payload twice");
}

#[test]
fn script_state_missing_label_invalidates_suspension_without_changing_state_node() {
    let owner = owner("transition");
    let access = owner.access();
    let class = access.native_class("TextBuffer").unwrap();
    let object = unsafe {
        access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap()
    };
    unsafe {
        access.initialize_execution(object).unwrap();
    }
    let frame = unsafe { (*object).state_frame.cast::<FStateFrame>() };
    let drops = Rc::new(Cell::new(0));
    let (node, state, mask, epoch) = unsafe {
        (*execution(frame)).payload =
            Some(Box::new(Payload { object: ptr::null_mut(), drops: drops.clone() }));
        ((*frame).node, (*frame).state_node, (*frame).probe_mask, (*execution(frame)).epoch)
    };
    access.goto_label(object, 0).expect("clear missing label");
    unsafe {
        assert_eq!((*execution(frame)).epoch, epoch + 1);
        assert_eq!((*frame).node, node);
        assert_eq!((*frame).state_node, state);
        assert_eq!((*frame).probe_mask, mask);
        assert!((*frame).code.is_null());
    }
    assert_eq!(drops.get(), 1);
}
