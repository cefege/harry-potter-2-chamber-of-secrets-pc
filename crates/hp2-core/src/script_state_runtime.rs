//! Semantic state continuations; raw frame fields remain compatibility metadata.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::script_runtime::ScriptRootRegion;
use crate::script_state::{self, StateFrameLease, SuspendedStatePayload};
use hp2_abi::engine::generated::{FStateFrame, UObject, UStruct};
use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::ptr;

/// One original statement, lowered to ordinary Rust rather than an opcode step.
///
/// # Safety
/// The body obeys the original evaluation/callback order, publishes its next
/// observable marker before reentry, and retains no Rust payload borrow across it.
pub type NativeStateBody =
    for<'owner> unsafe fn(CoreAccess<'owner>, *mut UObject, &StateContext) -> RuntimeResult<StateStep>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StateStep {
    Continue,
    Suspended,
    Stopped,
}

/// A semantic entry and the corresponding legitimate original save position.
#[derive(Clone, Copy, Debug)]
pub struct NativeStateContinuation {
    pub name: &'static str,
    pub legacy_offset: i32,
    pub body: NativeStateBody,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum StateBackend {
    #[default]
    Unbound,
    Native(Option<&'static NativeStateContinuation>),
}

/// A callback-safe statement scope, not an execution-frame interface.
/// Payload borrows are deliberately short; the collector visits their slots
/// through the same pinned root chain as compiled function calls.
pub struct StateContext {
    frame: *mut FStateFrame,
    node: *mut UStruct,
    epoch: u64,
    payload: UnsafeCell<Option<Box<dyn SuspendedStatePayload>>>,
}

impl StateContext {
    /// Whether this statement still owns the frame. Iterator drivers check
    /// between selections and body statements, never midway through an expression.
    #[inline]
    pub fn is_current(&self) -> bool {
        // SAFETY: the dispatch lease retains the allocation for this entire scope.
        unsafe { (*script_state::execution(self.frame)).epoch == self.epoch }
    }

    /// Publishes the next original statement position before a collecting,
    /// saving or state-changing callback. A preempted statement may finish its
    /// remaining effects, but must not overwrite its replacement's continuation.
    pub fn publish_next(&self, next: &'static NativeStateContinuation) -> RuntimeResult<bool> {
        if !self.is_current() {
            return Ok(false);
        }
        // SAFETY: the live frame's node is canonical and verified before entry;
        // no script callback occurs while checking/publishing this marker.
        let script = unsafe {
            let node = ptr::addr_of!((*self.frame).node).read().cast::<UStruct>();
            if node.is_null() {
                return Err(RuntimeError::new("Native state has no code owner"));
            }
            ptr::addr_of!((*node).script).read()
        };
        if next.legacy_offset < 0 || next.legacy_offset >= script.num || script.data.is_null() {
            return Err(RuntimeError::new("Native state resume marker is outside its original script"));
        }
        unsafe {
            (*script_state::execution(self.frame)).backend = StateBackend::Native(Some(next));
            ptr::addr_of_mut!((*self.frame).code)
                .write(script.data.cast::<u8>().add(next.legacy_offset as usize));
        }
        Ok(true)
    }

    /// Attributes the complete original statement to its source even after preemption.
    pub(crate) fn call_site(
        &self,
        object: *mut UObject,
        position: &'static NativeStateContinuation,
    ) -> RuntimeResult<crate::script_call::NativeCaller> {
        self.publish_next(position)?;
        Ok(crate::script_call::NativeCaller {
            object,
            node: self.node,
            offset: position.legacy_offset as u32,
        })
    }

    /// A latent native may leave no action armed (for example, an already finished animation).
    pub fn step_result(&self) -> StateStep {
        // SAFETY: the statement's lease retains the allocation across callbacks.
        if unsafe { ptr::addr_of!((*self.frame).latent_action).read() } == 0 {
            StateStep::Continue
        } else {
            StateStep::Suspended
        }
    }

    /// Runs `visit` with the active cross-yield locals, or returns `None` when
    /// no payload of type `T` is installed. The borrow cannot outlive `visit`.
    ///
    /// # Safety
    /// `visit` must not run a script callback, collection, state transition, or
    /// any operation that visits/mutates the active payload, and must not call
    /// back into this context's payload accessors.
    pub unsafe fn with_payload<T: SuspendedStatePayload, R>(
        &self,
        visit: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        // SAFETY: the caller excludes overlapping borrows and collecting callbacks
        // for the duration of `visit`, which is the whole life of this borrow.
        let payload = unsafe { (&mut *self.payload.get()).as_deref_mut()? };
        (payload as &mut dyn std::any::Any).downcast_mut().map(visit)
    }

    /// Installs actual cross-yield locals. Existing payload destruction is
    /// CPU-only, as required by SuspendedStatePayload's contract.
    ///
    /// # Safety
    /// No borrow into the prior payload remains live.
    pub unsafe fn replace_payload(&self, payload: Box<dyn SuspendedStatePayload>) {
        unsafe {
            *self.payload.get() = Some(payload);
        }
    }

    /// Applies the canonical inherited-label and latent-cancellation policy.
    ///
    /// # Safety
    /// `object` is the live receiver in this owner's synchronous statement scope.
    pub unsafe fn goto_label(
        &self,
        access: CoreAccess<'_>,
        object: *mut UObject,
        label: i32,
    ) -> RuntimeResult<i32> {
        access.goto_label_or_warn(object, label)
    }

    fn commit_step(&self, step: StateStep) -> RuntimeResult<()> {
        match step {
            StateStep::Stopped => unsafe {
                (*script_state::execution(self.frame)).backend = StateBackend::Native(None);
                ptr::addr_of_mut!((*self.frame).code).write(ptr::null_mut());
                *self.payload.get() = None;
            },
            StateStep::Suspended => {
                if unsafe { ptr::addr_of!((*self.frame).latent_action).read() } == 0 {
                    return Err(RuntimeError::new("Native state suspended without a latent action"));
                }
            }
            StateStep::Continue => {}
        }
        Ok(())
    }
}

/// Retains compatibility storage across a poll or statement that reinitializes
/// execution. Detachment is observable without dereferencing a retired actor.
pub struct ScriptStateLease {
    inner: StateFrameLease,
}

impl ScriptStateLease {
    pub fn is_attached(&self) -> bool {
        self.inner.is_attached()
    }
}

impl CoreAccess<'_> {
    /// # Safety
    /// `frame` is a live Core-owned state allocation, not an SDK stack mirror.
    pub unsafe fn retain_script_state_frame(self, frame: *mut FStateFrame) -> ScriptStateLease {
        ScriptStateLease { inner: unsafe { script_state::lease(frame) } }
    }

    /// Runs one native semantic statement, or a reference statement when enabled.
    /// A native error is returned directly; converted states never retry in the interpreter.
    /// Returns false if a callback detached this frame from its receiver.
    ///
    /// # Safety
    /// `frame` is the receiver's live owned frame. Reference result storage meets
    /// execute_state_frame_step's contract. The caller stops using the receiver
    /// when this returns false and retains storage across the surrounding poll.
    pub unsafe fn execute_script_state_step(
        self,
        frame: *mut FStateFrame,
        result: *mut c_void,
    ) -> RuntimeResult<bool> {
        unsafe { self.execute_script_state_step_owned(frame, result, false) }
    }

    /// Executes one state statement, owning and destroying its discarded VM result.
    ///
    /// # Errors
    /// Returns the original statement or result-teardown error.
    ///
    /// # Safety
    /// `frame` is the receiver's live Core-owned state allocation. The caller
    /// retains it across the surrounding poll and stops using its receiver if
    /// the result is `false`.
    pub unsafe fn execute_discarded_script_state_step(self, frame: *mut FStateFrame) -> RuntimeResult<bool> {
        unsafe { self.execute_script_state_step_owned(frame, ptr::null_mut(), true) }
    }

    unsafe fn execute_script_state_step_owned(
        self,
        frame: *mut FStateFrame,
        result: *mut c_void,
        discarded: bool,
    ) -> RuntimeResult<bool> {
        let lease = unsafe { script_state::lease(frame) };
        let backend = unsafe { (*script_state::execution(frame)).backend };
        match backend {
            StateBackend::Unbound => {
                #[cfg(any(test, feature = "script-reference"))]
                {
                    let mut object = unsafe { ptr::addr_of!((*frame).object).read().cast::<UObject>() };
                    let mut node = unsafe { ptr::addr_of!((*frame).node).read().cast::<UObject>() };
                    let roots = [
                        ScriptRootRegion::Object { slot: &mut object },
                        ScriptRootRegion::Object { slot: &mut node },
                    ];
                    unsafe {
                        self.with_script_roots(&roots, || {
                            self.execute_interpreted_state_statement(frame, result, discarded)?;
                            if lease.is_attached() {
                                self.observe_vm(crate::core_access::VmObservation::StateBodyStep {
                                    object,
                                    node,
                                    native: false,
                                })?;
                            }
                            Ok(())
                        })?;
                    }
                }
                #[cfg(not(any(test, feature = "script-reference")))]
                {
                    let _ = (result, discarded);
                    if unsafe { ptr::addr_of!((*frame).code).read() }.is_null() {
                        return Err(RuntimeError::new("Stopped unbound state was dispatched"));
                    }
                    return Err(RuntimeError::new("Active state has no compiled continuation"));
                }
            }
            StateBackend::Native(None) => {
                return Err(RuntimeError::new("Stopped native state was dispatched"));
            }
            StateBackend::Native(Some(continuation)) => {
                self.require_script_execution()?;
                unsafe {
                    self.verify_state_frame_execution(frame)?;
                }
                let mut object = unsafe { ptr::addr_of!((*frame).object).read().cast::<UObject>() };
                let mut node = unsafe { ptr::addr_of!((*frame).node).read().cast::<UObject>() };
                if !self.contains_object(object) || !self.contains_object(node) {
                    return Err(RuntimeError::new("Native state records are not canonical"));
                }
                let execution = unsafe { script_state::execution(frame) };
                let context = StateContext {
                    frame,
                    node: node.cast(),
                    epoch: unsafe { (*execution).epoch },
                    payload: UnsafeCell::new(unsafe { (*execution).payload.take() }),
                };
                let roots = [
                    ScriptRootRegion::Object { slot: &mut object },
                    ScriptRootRegion::Object { slot: &mut node },
                    ScriptRootRegion::SuspendedStatePayload { slot: context.payload.get() },
                ];
                // No frame/payload Rust reference is held across this callback.
                let outcome = unsafe {
                    self.with_script_roots(&roots, || {
                        let step = self
                            .script_runtime()
                            .with_state_lvalues(|| (continuation.body)(self, object, &context))?;
                        if lease.is_attached() && context.is_current() {
                            context.commit_step(step)?;
                        }
                        if lease.is_attached() {
                            self.observe_vm(crate::core_access::VmObservation::StateBodyStep {
                                object,
                                node,
                                native: true,
                            })?;
                        }
                        Ok(step)
                    })
                };
                if lease.is_attached() && context.is_current() {
                    let execution = unsafe { script_state::execution(frame) };
                    let payload = context.payload.into_inner();
                    unsafe {
                        (*execution).payload = payload;
                    }
                }
                outcome?;
            }
        }
        Ok(lease.is_attached())
    }
}

#[cfg(test)]
#[path = "script_state_runtime_tests.rs"]
mod tests;
