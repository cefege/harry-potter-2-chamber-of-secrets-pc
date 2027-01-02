//! Ownership of persistent ABI state frames and suspended native payloads.
use crate::core_access::RuntimeResult;
use crate::object_archive::ObjectArchive;
use crate::script_state_runtime::StateBackend;
use hp2_abi::engine::generated::FStateFrame;
use std::{any::Any, ffi::c_void, ptr};

/// A typed suspension payload whose object references participate in Core GC.
///
/// # Safety
/// Implementations must visit every retained Core object reference, must not
/// reenter script execution or release this payload during visitation, and their
/// destructors must not reenter Core.
pub unsafe trait SuspendedStatePayload: Any {
    /// # Safety
    /// The archive is a reference visitor and all payload slots remain live for
    /// the synchronous traversal.
    unsafe fn serialize_references(&mut self, archive: &ObjectArchive<'_>) -> RuntimeResult<()>;
}

pub(crate) struct StateExecution {
    pub epoch: u64,
    pub backend: StateBackend,
    pub payload: Option<Box<dyn SuspendedStatePayload>>,
}

#[repr(C)]
struct OwnedStateFrame {
    frame: FStateFrame,
    execution: StateExecution,
    leases: usize,
    attached: bool,
}

const _: () = {
    assert!(std::mem::offset_of!(OwnedStateFrame, frame) == 0);
    assert!(std::mem::align_of::<OwnedStateFrame>() == std::mem::align_of::<FStateFrame>());
    assert!(std::mem::size_of::<FStateFrame>() == 72);
};

/// Allocates a fully initialized persistent state frame for an object.
pub fn allocate(object: *mut c_void, class: *mut c_void) -> *mut FStateFrame {
    let mut allocation = Box::<OwnedStateFrame>::new_uninit();
    let owned = allocation.as_mut_ptr();
    // SAFETY: Each field is initialized exactly once in the fresh allocation.
    // The raw prefix is zeroed in place, including its otherwise opaque padding.
    unsafe {
        let frame = ptr::addr_of_mut!((*owned).frame);
        frame.write_bytes(0, 1);
        // The zeroed prefix is a valid frame of plain pointers and integers, so
        // the caller's pointers are stored by assignment and never dereferenced.
        (*frame).node = class;
        (*frame).object = object;
        (*frame).state_node = class;
        (*frame).probe_mask = u64::MAX;
        ptr::addr_of_mut!((*owned).execution).write(StateExecution {
            epoch: 0,
            backend: StateBackend::Unbound,
            payload: None,
        });
        ptr::addr_of_mut!((*owned).leases).write(0);
        ptr::addr_of_mut!((*owned).attached).write(true);
        Box::into_raw(allocation.assume_init()).cast()
    }
}

/// # Safety
/// `frame` is a live attached allocation returned by [`allocate`]. It must be
/// released exactly once, and the owner must not use it after release.
pub unsafe fn release(frame: *mut FStateFrame) {
    if frame.is_null() {
        return;
    }
    let owned = frame.cast::<OwnedStateFrame>();
    // SAFETY: The caller owns the attached allocation; leases defer its free.
    unsafe {
        (*owned).attached = false;
        invalidate(frame);
        if (*owned).leases == 0 {
            drop(Box::from_raw(owned));
        }
    }
}

/// # Safety
/// `frame` is a live allocation returned by [`allocate`], retained by its
/// owner or a lease. Do not retain the returned pointer across script callbacks.
pub(crate) unsafe fn execution(frame: *mut FStateFrame) -> *mut StateExecution {
    unsafe { ptr::addr_of_mut!((*frame.cast::<OwnedStateFrame>()).execution) }
}

/// # Safety
/// `frame` is a live allocation returned by [`allocate`]. Payload destruction
/// cannot call into Core.
pub(crate) unsafe fn invalidate(frame: *mut FStateFrame) {
    // SAFETY: Exclusive access to the sidecar is required by the caller.
    unsafe {
        let state = execution(frame);
        (*state).epoch = (*state).epoch.wrapping_add(1);
        (*state).backend = StateBackend::Unbound;
        (*state).payload = None;
    }
}

/// Keeps a detached state allocation alive through synchronous reentry.
pub(crate) struct StateFrameLease {
    frame: *mut FStateFrame,
}
impl StateFrameLease {
    pub fn is_attached(&self) -> bool {
        // SAFETY: This lease keeps the allocation alive.
        unsafe { (*self.frame.cast::<OwnedStateFrame>()).attached }
    }
}
impl Drop for StateFrameLease {
    fn drop(&mut self) {
        // SAFETY: The allocation stays live until the last lease is dropped.
        unsafe {
            let owned = self.frame.cast::<OwnedStateFrame>();
            (*owned).leases -= 1;
            if (*owned).leases == 0 && !(*owned).attached {
                drop(Box::from_raw(owned));
            }
        }
    }
}

/// # Safety
/// `frame` is a live allocation returned by [`allocate`], currently owned or
/// retained by another lease, on the serialized engine thread.
pub(crate) unsafe fn lease(frame: *mut FStateFrame) -> StateFrameLease {
    unsafe {
        let owned = frame.cast::<OwnedStateFrame>();
        (*owned).leases = (*owned).leases.checked_add(1).expect("state frame lease count overflow");
    }
    StateFrameLease { frame }
}

/// # Safety
/// The frame is attached and the archive performs synchronous reference visits;
/// no payload mutation or script execution may reenter during traversal.
pub(crate) unsafe fn serialize_payload_references(
    frame: *mut FStateFrame,
    archive: &ObjectArchive<'_>,
) -> RuntimeResult<()> {
    let state = unsafe { execution(frame) };
    if let Some(payload) = unsafe { &mut (*state).payload } {
        unsafe {
            payload.serialize_references(archive)?;
        }
    }
    Ok(())
}

/// Rejects a save whose raw `FStateFrame::code` disagrees with the native
/// semantic resume marker, so a legacy offset is always derived from the
/// published marker and never from an unmapped or stale write.
///
/// # Safety
/// `frame` is a live allocation returned by [`allocate`] whose node is null or
/// a live script node.
pub(crate) unsafe fn verify_published_marker(frame: *mut FStateFrame) -> RuntimeResult<()> {
    // SAFETY: the caller retains the frame; this check never calls back.
    let (backend, code, node) = unsafe { ((*execution(frame)).backend, (*frame).code, (*frame).node) };
    match backend {
        StateBackend::Unbound => Ok(()),
        StateBackend::Native(None) if code.is_null() => Ok(()),
        StateBackend::Native(None) => Err(crate::core_access::RuntimeError::new(
            "Native state frame has a legacy code offset without a published resume marker",
        )),
        StateBackend::Native(Some(continuation)) => {
            let expected = if node.is_null() {
                ptr::null()
            } else {
                // SAFETY: a native backend is only installed for a live state node.
                let script = unsafe { (*node.cast::<hp2_abi::engine::generated::UStruct>()).script };
                script.data.cast::<u8>().wrapping_add(continuation.legacy_offset as usize).cast_const()
            };
            if code.cast_const() == expected && !expected.is_null() {
                Ok(())
            } else {
                Err(crate::core_access::RuntimeError::new(
                    "Native state frame code differs from its published resume marker",
                ))
            }
        }
    }
}

#[cfg(test)]
#[path = "script_state_tests.rs"]
mod tests;
