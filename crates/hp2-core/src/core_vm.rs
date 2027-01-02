//! Direct Core event execution and canonical Core VM native binding.

#[cfg(any(test, feature = "script-reference"))]
use crate::canonical_vm_native::{CanonicalVmNative, FrameFreeNativeSpec};
use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::core_native_catalog;
use crate::object_owner::{CanonicalNativeBinding, OwnedFunctionRecord};
#[cfg(any(test, feature = "script-reference"))]
use crate::vm_owner::{VmExecutor, VmHost};
use hp2_abi::engine::generated::{FFrame, FStateFrame, TArrayRaw, UField, UFunction, UObject, UTexture};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    marker::PhantomData,
    ptr,
};

#[path = "core_vm_call.rs"]
mod call;
#[path = "core_vm_context.rs"]
mod context;
#[path = "core_vm_execute.rs"]
mod execute;
#[cfg(any(test, feature = "script-reference"))]
#[path = "core_vm_flow.rs"]
mod flow;
#[path = "core_vm_hooks.rs"]
mod hooks;
#[cfg(any(test, feature = "script-reference"))]
#[path = "core_vm_host.rs"]
mod host;
#[cfg(any(test, feature = "script-reference"))]
#[path = "core_vm_ops.rs"]
mod ops;
#[path = "core_vm_runtime.rs"]
mod runtime;
#[path = "core_vm_values.rs"]
mod values;

pub(crate) use call::missing_native_function_error;
#[cfg(any(test, feature = "script-reference"))]
use call::{call_function, call_marshalled, evaluate_string};
#[cfg(any(test, feature = "script-reference"))]
use flow::{event_boundary, execute_flow, execute_system};
#[cfg(any(test, feature = "script-reference"))]
use hooks::script_body_binding;
use hooks::{
    accept_vm_event, script_observers, script_post_call_hook, script_pre_observers, script_scope_enter,
    script_scope_exit,
};
#[cfg(any(test, feature = "script-reference"))]
use ops::{execute_call, execute_call_with, execute_property, execute_property_with, execute_string};
#[cfg(any(test, feature = "script-reference"))]
pub(crate) use runtime::run_native_iterator;
#[cfg(any(test, feature = "script-reference"))]
use runtime::run_script_scope;
pub(crate) use runtime::{
    check_runaway, commandlet_main_owned, complete_script_hooks, log_frame, log_frame_message,
    redirect_script_function, run_compiled_script_scope,
};
use runtime::{external_binding, to_string};
use values::{array_allocator, array_error, self_name_text, trace_path};
#[cfg(any(test, feature = "script-reference"))]
use values::{assign_string_constant, convert_string, object_path_text, string_argument};
pub(crate) use values::{
    construct_function_parameters, construct_function_values, destroy_function_values, formatted_vm_number,
    formatted_vm_rotator, formatted_vm_vector, release_string, write_string,
};

/// Lexical metadata for a single authenticated state parser, never a function frame.
pub(crate) struct InterpretedStateStatement {
    parser: *mut FFrame,
    frame: *mut FStateFrame,
    epoch: u64,
    lease: crate::script_state::StateFrameLease,
    #[cfg(any(test, feature = "script-reference"))]
    discard: Cell<*mut c_void>,
    previous: *const InterpretedStateStatement,
}

impl InterpretedStateStatement {
    fn is_current(&self) -> bool {
        // The lease retains the allocation even if a callback detached it.
        self.lease.is_attached()
            && unsafe { (*crate::script_state::execution(self.frame)).epoch == self.epoch }
    }

    unsafe fn find(mut current: *const Self, parser: *mut FFrame) -> *const Self {
        while !current.is_null() {
            if unsafe { (*current).parser == parser } {
                return current;
            }
            current = unsafe { (*current).previous };
        }
        ptr::null()
    }

    /// The statement lease and lexical scope retain this marker slot across reentry.
    #[cfg(any(test, feature = "script-reference"))]
    unsafe fn with_discarded_result<T>(
        statement: *const Self,
        result: *mut c_void,
        run: impl FnOnce() -> T,
    ) -> T {
        if statement.is_null() {
            return run();
        }
        struct RestoreDiscard<'a> {
            slot: &'a Cell<*mut c_void>,
            previous: *mut c_void,
        }
        impl Drop for RestoreDiscard<'_> {
            fn drop(&mut self) {
                self.slot.set(self.previous);
            }
        }
        let slot = unsafe { &(*statement).discard };
        let _restore = RestoreDiscard { slot, previous: slot.replace(result) };
        run()
    }
}

#[cfg(any(test, feature = "script-reference"))]
struct InterpretedStatementGuard {
    slot: *const Cell<*const InterpretedStateStatement>,
    previous: *const InterpretedStateStatement,
}

#[cfg(any(test, feature = "script-reference"))]
impl Drop for InterpretedStatementGuard {
    fn drop(&mut self) {
        // The owner outlives this lexical scope; no callback occurs in Drop.
        unsafe {
            (*self.slot).set(self.previous);
        }
    }
}

/// A synchronous, post-script-call hook. The records and parameter storage are
/// borrowed only for the call. The hook must not retain them. It may reenter
/// the VM; calls made while the hook runs are not observed by this hook.
pub type ScriptPostCallHook =
    for<'a> unsafe fn(CoreAccess<'a>, *mut UObject, *mut UFunction, *const u8, usize) -> RuntimeResult<()>;

/// A pre-call hook may consume a void script call after validating its frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptPreCallDecision {
    Continue,
    Consume,
}
pub type ScriptPreCallHook = for<'a> unsafe fn(
    CoreAccess<'a>,
    *mut UObject,
    *mut UFunction,
    *const u8,
    usize,
) -> RuntimeResult<ScriptPreCallDecision>;

/// Enter and exit surround the original script body. Exit also runs on error.
/// Both callbacks run under the active VM record-lifetime contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptScopePhase {
    Enter,
    Exit { succeeded: bool },
}
pub type ScriptScopeHook = for<'a> unsafe fn(
    CoreAccess<'a>,
    *mut UObject,
    *mut UFunction,
    *const u8,
    usize,
    ScriptScopePhase,
) -> RuntimeResult<()>;
type ResolvedScopeSelector =
    for<'a> unsafe fn(CoreAccess<'a>, *mut UObject, *mut UFunction) -> RuntimeResult<bool>;
#[derive(Clone)]
enum ScriptScopeSelection {
    Fixed(Vec<(*mut UFunction, i32)>),
    Resolved(ResolvedScopeSelector),
}
#[derive(Clone)]
struct ScriptScopeObserver {
    key: &'static str,
    selection: ScriptScopeSelection,
    callback: ScriptScopeHook,
}

/// A synchronous Rust replacement for an interpreted function body.
///
/// The canonical VM owns the frame, scope observers and post-call hooks. The
/// callback must not retain any record or frame, and all records must remain
/// stable through reentry, as for an interpreted body.
pub type ScriptBodyReplacement = for<'a> unsafe fn(
    CoreAccess<'a>,
    *mut UObject,
    *mut UFunction,
    *mut FFrame,
) -> RuntimeResult<ScriptPreCallDecision>;

/// A body replacement that receives the original VM return destination.
///
/// The destination is the VM's effective body result, including its return-local
/// slot when the caller discards the explicit result. The callback must validate
/// the reflected layout before writing, preserve direct-result aliasing and
/// partial writes, and never retain the destination.
pub type ScriptBodyResultReplacement = for<'a> unsafe fn(
    CoreAccess<'a>,
    *mut UObject,
    *mut UFunction,
    *mut FFrame,
    *mut c_void,
) -> RuntimeResult<ScriptPreCallDecision>;

/// Evaluates a plain input inside the original interpreted call's storage owner.
///
/// The callback consumes the current argument, writes its real destination and
/// preserves the original expression/error protocol. It must not retain any
/// frame, property, destination or borrowed execution capability. Its selected
/// unmanaged scalar ABI and operands must be admitted before body effects.
pub type ScriptPlainArgument = for<'owner, 'call, 'vm> unsafe fn(
    CoreAccess<'owner>,
    &'call ScriptCallArguments<'vm>,
    *mut FFrame,
    *mut hp2_abi::engine::generated::UProperty,
    *mut c_void,
) -> RuntimeResult<()>;

/// Evaluates one assignment value after the canonical Let resolves its lvalue.
///
/// `context` is the owner's current RHS context, and the destination is its
/// real lvalue or already-installed null-assignment sink. The callback consumes
/// the actual operand once, preserves its width/write/error protocol, and must
/// not retain the frame, destination, context or borrowed execution capability.
pub type ScriptAssignmentValue = for<'owner, 'call, 'vm> unsafe fn(
    CoreAccess<'owner>,
    &'call ScriptCallArguments<'vm>,
    *mut FFrame,
    *mut c_void,
    *mut c_void,
) -> RuntimeResult<()>;

/// Borrowed expression operations on the original scoped VM executor.
///
/// This capability cannot outlive its call-argument, assignment-value, or
/// native-tile float scope.
/// It holds no mutable borrow of host state during synchronous reentry.
pub struct ScriptCallArguments<'vm> {
    step: &'vm dyn Fn(*mut FFrame, *mut c_void) -> RuntimeResult<()>,
    dispatch: &'vm dyn Fn(u8, *mut c_void, *mut FFrame, *mut c_void) -> RuntimeResult<()>,
    finish: &'vm dyn Fn(*mut FFrame) -> RuntimeResult<()>,
    body_script_base: *const u8,
    body_script_length: usize,
}

impl std::fmt::Debug for ScriptCallArguments<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptCallArguments").finish_non_exhaustive()
    }
}

impl ScriptCallArguments<'_> {
    /// Returns the original body script identity captured by this scope's owner.
    ///
    /// This is not a query of the current frame or its live metadata. The tuple
    /// does not validate admission, own or keep storage alive, permit mutation,
    /// or authorize execution or use of a suspended frame. Establish admission,
    /// bounds and all existing storage/operand contracts before using offsets.
    /// Never retain this capability or its storage beyond the synchronous scope.
    #[must_use]
    pub fn body_script_snapshot(&self) -> (*const u8, usize) {
        (self.body_script_base, self.body_script_length)
    }

    /// Evaluates the next live argument through the same canonical executor.
    ///
    /// # Errors
    /// Returns the first canonical expression failure.
    ///
    /// # Safety
    /// The frame belongs to this synchronous invocation; its live cursor and
    /// result satisfy `VmExecutor::step_argument`. Do not step a suspended frame.
    pub unsafe fn step_argument(&self, frame: *mut FFrame, result: *mut c_void) -> RuntimeResult<()> {
        (self.step)(frame, result)
    }

    /// Dispatches an already consumed operand without replaying its opcode.
    ///
    /// # Errors
    /// Returns the canonical operand/native error, including expression returns.
    ///
    /// # Safety
    /// The opcode, context, frame and result are the current live operand of
    /// this invocation and satisfy the canonical VM dispatch contract.
    pub unsafe fn dispatch_operand(
        &self,
        opcode: u8,
        object: *mut c_void,
        frame: *mut FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<()> {
        (self.dispatch)(opcode, object, frame, result)
    }

    /// Consumes the current argument terminator and optional debug expression.
    ///
    /// # Errors
    /// Returns the first canonical debug-expression failure.
    ///
    /// # Safety
    /// The current frame/cursor satisfies `VmExecutor::finish_arguments` in this
    /// invocation, including readable terminator and following opcode storage.
    pub unsafe fn finish_arguments(&self, frame: *mut FFrame) -> RuntimeResult<()> {
        (self.finish)(frame)
    }
}

/// A lexical bridge to the current native tile invocation's argument owners.
///
/// Private closures borrow the matching current frame. Each top-level input
/// creates its own canonical host; nested float work shares that input's host.
/// The scope owns no Canvas, texture, script, frame or destination storage.
pub struct NativeTileScope<'vm> {
    step_texture: &'vm dyn Fn(*mut *mut UTexture) -> RuntimeResult<()>,
    step_float: &'vm dyn Fn(*mut f32) -> RuntimeResult<()>,
    finish: &'vm dyn Fn() -> RuntimeResult<()>,
}

impl std::fmt::Debug for NativeTileScope<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("NativeTileScope").finish_non_exhaustive()
    }
}

impl NativeTileScope<'_> {
    /// Steps the actual native runner's pointer-typed texture input once.
    ///
    /// # Errors
    /// Returns the first canonical operand error, preserving earlier effects.
    ///
    /// # Safety
    /// Use only in this scope's currently executing native invocation and its
    /// original slot order. The actual pointer-width destination is initialized,
    /// writable and live through reentry. Do not retain it or this scope, or use
    /// a suspended frame's scope. The current expression fully writes its type.
    pub unsafe fn step_texture(&self, destination: *mut *mut UTexture) -> RuntimeResult<()> {
        (self.step_texture)(destination)
    }

    /// Steps the actual native runner's current float input once.
    ///
    /// # Errors
    /// Returns the first selected or canonical operand failure.
    ///
    /// # Safety
    /// Use only in this scope's currently executing native invocation and its
    /// original slot order. The actual f32 destination is initialized, writable
    /// and live through reentry. Current operands satisfy the canonical typed
    /// contract and this handoff's fully-writing requirement. No capability or destination can escape or
    /// operate a suspended parent; do not replace the actual native local.
    pub unsafe fn step_float(&self, destination: *mut f32) -> RuntimeResult<()> {
        (self.step_float)(destination)
    }

    /// Finishes the current native invocation with its independent fresh host.
    ///
    /// # Errors
    /// Returns the first terminator or optional DebugInfo failure.
    ///
    /// # Safety
    /// Call once after the real runner's seven successful input steps, while
    /// this invocation is current. The live terminator and following opcode
    /// satisfy the canonical finish contract. Do not retain or reuse the scope.
    pub unsafe fn finish_arguments(&self) -> RuntimeResult<()> {
        (self.finish)()
    }
}

/// Selects one actual float expression on its own fresh native-argument host.
///
/// The evaluator consumes its current fully-writing f32 expression once. It
/// uses the borrowed arguments for same-host children/finish and never retains
/// frames, capabilities, destination or staging addresses. Snapshot identity
/// does not grant admission, storage ownership, liveness or execution authority.
pub type NativeTileFloat = for<'owner, 'call, 'operand> unsafe fn(
    CoreAccess<'owner>,
    &'call ScriptCallArguments<'operand>,
    *mut FFrame,
    *mut f32,
) -> RuntimeResult<()>;

/// Enters the Engine-owned seven-slot runner for one selected invocation.
///
/// The Engine entry preserves actual locals, order, finish and resource leaves.
/// It uses only its supplied current scope; it cannot retain it or execute a
/// suspended parent. The receiver obeys the original native ABI; the scope
/// replaces the argument frame and the call has no result.
pub type NativeTileEntry = for<'owner, 'call, 'native> unsafe fn(
    CoreAccess<'owner>,
    *mut UObject,
    &'call NativeTileScope<'native>,
) -> RuntimeResult<()>;

#[cfg(any(test, feature = "script-reference"))]
impl CoreAccess<'_> {
    /// Steps an admitted Context/native tile call with a lexical input selector.
    ///
    /// The real Context owns receiver, null warning, header and skip effects.
    /// Only its inner phase at the admitted live native site selects the Engine
    /// entry. All other live continuations dispatch once without replay. The
    /// Engine retains its seven actual locals and real Canvas/resource leaves.
    ///
    /// # Errors
    /// Rejects an absent or mismatched current replacement scope before frame
    /// access. Other failures preserve canonical effects and ordered contexts.
    ///
    /// # Safety
    /// Call only from the presently executing replacement, after its ordinary
    /// statement guard, with that invocation's live frame/result. Never use a
    /// suspended parent. Before effects, admit the immutable original script
    /// header and bytes, actual Canvas/native ABI and selected input widths.
    /// The caller must also establish that every actual continuation under
    /// permitted reentry satisfies this API's fully-writing typed contract;
    /// this does not predict or freeze future cursors or data. Expected
    /// pointers identify sites only; selected reads derive from the captured
    /// original allocation, which remains live for its full length.
    /// Identity/bounds alone do not establish storage life.
    /// Records, input destinations and code remain valid through synchronous
    /// reentry. The caller must uniquely identify the actual reviewed installed
    /// aggregate descriptor before body effects. `entry` preserves the original
    /// Engine runner; `evaluate_float` uses only each borrowed fresh host. No
    /// scope, frame, scratch/staging address or capability can escape. Neither
    /// callback may publish a frame to an observer or use a suspended parent.
    /// A nested callback cannot reuse this invocation while it is suspended.
    /// The complete actual continuation, including later inputs and finish,
    /// must satisfy the current native ABI on every permitted reentry.
    /// Live data and metadata need their existing validity, not blanket immutability.
    pub unsafe fn execute_script_context_tile_with(
        self,
        frame: *mut FFrame,
        result: *mut c_void,
        expected_context: *const u8,
        expected_native: *const u8,
        expected_canvas: *mut UObject,
        expected_binding: &'static FrameFreeNativeSpec,
        entry: NativeTileEntry,
        evaluate_float: NativeTileFloat,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        use crate::core_native_catalog::CoreNative;
        use crate::vm_owner::VmPropertyOp;
        const CONTEXT: u8 = 0x19;
        const TILE_HIGH: u8 = 0x61;
        const TILE_LOW: u8 = 0xd2;
        const TILE_INDEX: u16 = 466;
        #[derive(Clone, Copy)]
        enum ContextPhase {
            Receiver,
            Inner,
            Done,
        }

        let active = self.script_body_scope(frame)?;
        let original_base = active.script_base.cast_const();
        let original_length = active.script_length;
        let snapshot_offset = |site: *const u8, width: usize| {
            if original_base.is_null() {
                return None;
            }
            let offset = (site as usize).checked_sub(original_base as usize)?;
            let end = offset.checked_add(width)?;
            (end <= original_length).then_some(offset)
        };
        let native_offset = snapshot_offset(expected_native, 2);
        let sites_valid = snapshot_offset(expected_context, 1).is_some() && native_offset.is_some();
        // SAFETY: the matching current-body contract retains this original host
        // through the synchronous operation; a pointer match alone is not authority.
        let host = unsafe { &*active.host.cast::<VmHostState<'_>>() };
        let _masked = ActiveScriptScope::mask(host);
        let vm = VmExecutor::new(host);
        // SAFETY: the caller supplies a live guarded frame and valid actual
        // continuations. Sample the live object before the outer opcode as step does.
        let outcome = unsafe {
            let object = (*frame).object;
            let outer_site = (*frame).code.cast_const();
            crate::vm_frame::step_with(frame, object, result, |opcode, object, frame, result| {
                if !sites_valid || outer_site != expected_context || opcode != CONTEXT {
                    return vm.dispatch(opcode, object, frame, result);
                }
                let mut phase = ContextPhase::Receiver;
                let outcome = execute_property_with(
                    self,
                    host.lvalues(),
                    &host.assignment_sink,
                    &vm,
                    VmPropertyOp::Context,
                    object,
                    frame,
                    result,
                    &mut |next_frame, context, destination| {
                        let next_frame = next_frame.cast::<FFrame>();
                        let inner_phase = match phase {
                            ContextPhase::Receiver => {
                                phase = ContextPhase::Inner;
                                false
                            }
                            ContextPhase::Inner => {
                                phase = ContextPhase::Done;
                                true
                            }
                            ContextPhase::Done => false,
                        };
                        let native_site = (*next_frame).code.cast_const();
                        crate::vm_frame::step_with(
                            next_frame,
                            context,
                            destination,
                            |inner, context, next_frame, destination| {
                                if !inner_phase
                                    || next_frame != frame
                                    || expected_canvas.is_null()
                                    || context != expected_canvas.cast()
                                    || native_site != expected_native
                                    || inner != TILE_HIGH
                                    || !self.effective_frame_free_native_is(TILE_INDEX, expected_binding)
                                {
                                    return vm.dispatch_operand(inner, context, next_frame, destination);
                                }
                                // The already-consumed high byte belongs to the
                                // admitted two-byte span. A mismatch leaves low
                                // unconsumed for canonical dispatch exactly once.
                                let Some(offset) = native_offset else {
                                    return vm.dispatch_operand(inner, context, next_frame, destination);
                                };
                                // SAFETY: derive from the retained original script
                                // allocation, not numeric identity pointers. Its
                                // admitted length includes this checked two-byte span.
                                let expected_low = original_base.add(offset + 1);
                                let low_site = (*next_frame).code.cast_const();
                                if low_site != expected_low || expected_low.read() != TILE_LOW {
                                    return vm.dispatch_operand(inner, context, next_frame, destination);
                                }
                                let _low =
                                    crate::vm_bytecode::read::<u8>(ptr::addr_of_mut!((*next_frame).code));
                                let step_texture = |value: *mut *mut UTexture| {
                                    // SAFETY: the Engine runner supplies its actual
                                    // initialized pointer local in current slot order.
                                    self.vm_step_argument(next_frame, value.cast())
                                };
                                let step_float = |value: *mut f32| {
                                    let input_host = VmHostState {
                                        access: self,
                                        own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
                                        shared_lvalues: ptr::null(),
                                        assignment_sink: std::cell::UnsafeCell::new([0; 16]),
                                    };
                                    let input_vm = VmExecutor::new(&input_host);
                                    let step = |frame, result| input_vm.step_argument(frame, result);
                                    let dispatch = |opcode, object, frame, result| {
                                        input_vm.dispatch_operand(opcode, object, frame, result)
                                    };
                                    let finish = |frame| input_vm.finish_arguments(frame);
                                    let arguments = ScriptCallArguments {
                                        step: &step,
                                        dispatch: &dispatch,
                                        finish: &finish,
                                        body_script_base: original_base,
                                        body_script_length: original_length,
                                    };
                                    // SAFETY: the current input owns this fresh host
                                    // and real f32 destination through the callback.
                                    evaluate_float(self, &arguments, next_frame, value)
                                };
                                let finish = || self.vm_finish_arguments(next_frame);
                                let scope = NativeTileScope {
                                    step_texture: &step_texture,
                                    step_float: &step_float,
                                    finish: &finish,
                                };
                                // Preserve the ORIGINAL resolved binding identity,
                                // not the alternate entry's pointer, in the wrapper.
                                let original = CanonicalNativeBinding::FrameFree(expected_binding);
                                entry(self, context.cast(), &scope).map_err(|error| {
                                    error.with_context(&crate::vm_owner::native_error_context(
                                        original,
                                        u32::from(TILE_INDEX),
                                    ))
                                })
                            },
                        )
                    },
                );
                outcome.map_err(|error| {
                    error.with_context(&format!(
                        "Core native {:?} (25)",
                        CanonicalNativeBinding::Core(CoreNative::intUObjectexecContext)
                    ))
                })
            })
        };
        outcome.map_err(|error| error.with_context("stepping Core VM bytecode"))
    }
}

/// Original top-level statement state for a Rust-replaced interpreted body.
///
/// The 1024-byte statement result area has the same alignment and initial
/// FString-header clearing as `VmExecutor::run_script`. Keep one instance for
/// the whole body, including loops; never replace it with a null result slot.
pub struct ScriptBodyStatements {
    #[cfg(any(test, feature = "script-reference"))]
    result: std::mem::MaybeUninit<[u128; 64]>,
    #[cfg(any(test, feature = "script-reference"))]
    steps: u64,
}

#[cfg(any(test, feature = "script-reference"))]
impl ScriptBodyStatements {
    /// Starts the original zero-based guard count and statement result area.
    pub fn new() -> Self {
        let mut result = std::mem::MaybeUninit::<[u128; 64]>::uninit();
        // SAFETY: only the FString header is initialized, as in run_script.
        unsafe {
            result.as_mut_ptr().cast::<u8>().write_bytes(0, std::mem::size_of::<TArrayRaw>());
        }
        Self { result, steps: 0 }
    }

    /// Captures, validates and guards one original body statement on its active host.
    ///
    /// `None` means the body finished, including the captured Return operand and
    /// optional debug expression. `Some(code)` is the pre-guard cursor for an
    /// already-guarded non-Return statement. Its live cursor can now differ.
    /// Execute that live statement once in Rust or with `execute_script_body_step`;
    /// do not guard it again or normalize a redirected live Return.
    ///
    /// # Errors
    /// Preserves the original range, guard, return-expression and debug failures.
    ///
    /// # Safety
    /// Use only in the currently executing replacement with its original frame
    /// and this body's persistent statement state. All script storage, records,
    /// typed operands and result destinations remain live through reentry.
    /// Never use a suspended outer scope. No caller statement effect precedes
    /// this operation; the guard and captured Return own their original effects.
    pub unsafe fn begin(
        &mut self,
        access: CoreAccess<'_>,
        frame: *mut FFrame,
    ) -> RuntimeResult<Option<*mut u8>> {
        let active = access.script_body_scope(frame)?;
        // SAFETY: the same current-body protocol as the explicit argument API
        // guarantees this erased host is borrowed by its live lexical guard.
        let host = unsafe { &*active.host.cast::<VmHostState<'_>>() };
        let _masked = ActiveScriptScope::mask(host);
        let vm = VmExecutor::new(host);
        if active.script_length == 0 {
            return Ok(None);
        }
        if active.script_base.is_null() {
            return Err(RuntimeError::new("Core VM function has script bytes but no script storage"));
        }
        // SAFETY: scope identity and the unsafe caller guarantee a live frame.
        let code = unsafe { (*frame).code };
        if code.is_null() {
            return Ok(None);
        }
        if (code as usize).wrapping_sub(active.script_base as usize) >= active.script_length {
            return Err(RuntimeError::new("Core VM instruction pointer is outside function script")
                .with_context(&format!("function {:#x}", active.function as usize)));
        }
        host.check_runaway(active.object, active.function, frame, self.steps)
            .map_err(|error| error.with_context("checking Core VM runaway guard"))?;
        self.steps = self.steps.wrapping_add(1);
        // SAFETY: the captured byte remains readable after the guard. Stock
        // tests this byte, not the potentially redirected live frame cursor.
        if unsafe { code.read() } == 4 {
            unsafe {
                (*frame).code = code.add(1);
                vm.step(frame, active.body_result)?;
            }
            // SAFETY: valid return/debug continuations preserve the snapshot's
            // original readable storage, even if metadata now names another range.
            let next = unsafe { (*frame).code };
            if !next.is_null()
                && (next as usize).wrapping_sub(active.script_base as usize) < active.script_length
                && unsafe { next.read() } == 0x38
            {
                unsafe {
                    vm.step(frame, active.body_result)?;
                }
            }
            return Ok(None);
        }
        Ok(Some(code))
    }

    /// Checks and counts one original top-level statement before its effects.
    ///
    /// # Errors
    /// Propagates the original statement guard failure without counting it.
    ///
    /// # Safety
    /// The frame must meet `CoreAccess::check_script_frame_statement`'s contract.
    /// Its cursor must identify this statement, not a nested expression.
    pub unsafe fn before(&mut self, access: CoreAccess<'_>, frame: *mut FFrame) -> RuntimeResult<()> {
        // SAFETY: the caller owns the original frame and statement position.
        unsafe {
            access.check_script_frame_statement(frame, self.steps)?;
        }
        self.steps = self.steps.wrapping_add(1);
        Ok(())
    }

    /// Borrows the original statement scratch area for synchronous VM stepping.
    ///
    /// The pointer must not outlive or move with this state and must not be
    /// retained by callbacks. Expression-specific writes remain unsafe.
    pub fn result(&mut self) -> *mut c_void {
        self.result.as_mut_ptr().cast()
    }
}

#[cfg(any(test, feature = "script-reference"))]
impl Default for ScriptBodyStatements {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(
    not(any(test, feature = "script-reference")),
    expect(
        dead_code,
        reason = "installed in every build; invoked only by the bytecode evaluator behind script-reference"
    )
)]
enum ScriptBodyCallback {
    Body(ScriptBodyReplacement),
    Result(ScriptBodyResultReplacement),
}

#[derive(Clone)]
struct ScriptBodyBinding {
    key: &'static str,
    functions: Vec<(*mut UFunction, i32)>,
    #[cfg_attr(
        not(any(test, feature = "script-reference")),
        expect(
            dead_code,
            reason = "installed in every build; invoked only by the bytecode evaluator behind script-reference"
        )
    )]
    callback: ScriptBodyCallback,
}

#[derive(Clone)]
struct ScriptPreObserver {
    key: &'static str,
    functions: Vec<(*mut UFunction, i32)>,
    callback: ScriptPreCallHook,
}

#[derive(Clone, Copy)]
struct ScriptHook {
    functions: [*mut UFunction; 3],
    callback: ScriptPostCallHook,
}
#[derive(Clone)]
struct ScriptObserver {
    key: &'static str,
    functions: Vec<(*mut UFunction, i32)>,
    callback: ScriptPostCallHook,
}
#[derive(Clone, Copy)]
struct ScriptRedirect {
    object: *mut UObject,
    object_index: i32,
    from: *mut UFunction,
    from_index: i32,
    to: *mut UFunction,
    to_index: i32,
}
thread_local! {
    static SCRIPT_REDIRECT: Cell<Option<ScriptRedirect>> = const { Cell::new(None) };
    static SCRIPT_HOOK: Cell<Option<ScriptHook>> = const { Cell::new(None) };
    static SCRIPT_HOOK_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static SCRIPT_OBSERVERS: RefCell<Vec<ScriptObserver>> = const { RefCell::new(Vec::new()) };
    static SCRIPT_OBSERVERS_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static SCRIPT_BODY_BINDINGS: RefCell<Vec<ScriptBodyBinding>> = const { RefCell::new(Vec::new()) };
    static SCRIPT_PRE_OBSERVERS: RefCell<Vec<ScriptPreObserver>> = const { RefCell::new(Vec::new()) };
    static SCRIPT_PRE_OBSERVERS_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static SCRIPT_SCOPE_OBSERVERS: RefCell<Vec<ScriptScopeObserver>> = const { RefCell::new(Vec::new()) };
    static SCRIPT_SCOPE_CALLBACK_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

struct ScriptBodyGuard<'a> {
    key: &'static str,
    _access: PhantomData<CoreAccess<'a>>,
    _thread: PhantomData<std::rc::Rc<()>>,
}
impl Drop for ScriptBodyGuard<'_> {
    fn drop(&mut self) {
        SCRIPT_BODY_BINDINGS.with(|slot| slot.borrow_mut().retain(|binding| binding.key != self.key));
    }
}

struct ScriptScopeObserverGuard<'a> {
    key: &'static str,
    _access: PhantomData<CoreAccess<'a>>,
    _thread: PhantomData<std::rc::Rc<()>>,
}
impl Drop for ScriptScopeObserverGuard<'_> {
    fn drop(&mut self) {
        SCRIPT_SCOPE_OBSERVERS.with(|slot| slot.borrow_mut().retain(|item| item.key != self.key));
    }
}
struct ScriptScopeActiveGuard;
impl Drop for ScriptScopeActiveGuard {
    fn drop(&mut self) {
        SCRIPT_SCOPE_CALLBACK_ACTIVE.with(|active| active.set(false));
    }
}
struct ScriptPreObserverGuard<'a> {
    key: &'static str,
    _access: PhantomData<CoreAccess<'a>>,
    _thread: PhantomData<std::rc::Rc<()>>,
}
impl Drop for ScriptPreObserverGuard<'_> {
    fn drop(&mut self) {
        SCRIPT_PRE_OBSERVERS.with(|slot| slot.borrow_mut().retain(|item| item.key != self.key));
    }
}
struct ScriptPreObserversActiveGuard;
impl Drop for ScriptPreObserversActiveGuard {
    fn drop(&mut self) {
        SCRIPT_PRE_OBSERVERS_ACTIVE.with(|active| active.set(false));
    }
}
struct ScriptObserverGuard<'a> {
    key: &'static str,
    _access: PhantomData<CoreAccess<'a>>,
    _thread: PhantomData<std::rc::Rc<()>>,
}
impl Drop for ScriptObserverGuard<'_> {
    fn drop(&mut self) {
        SCRIPT_OBSERVERS.with(|slot| slot.borrow_mut().retain(|item| item.key != self.key));
    }
}
struct ScriptObserversActiveGuard;
impl Drop for ScriptObserversActiveGuard {
    fn drop(&mut self) {
        SCRIPT_OBSERVERS_ACTIVE.with(|active| active.set(false));
    }
}
struct ScriptRedirectGuard<'a>(PhantomData<CoreAccess<'a>>);
impl Drop for ScriptRedirectGuard<'_> {
    fn drop(&mut self) {
        SCRIPT_REDIRECT.with(|slot| slot.set(None));
    }
}
struct ScriptHookGuard<'a>(PhantomData<CoreAccess<'a>>);
impl Drop for ScriptHookGuard<'_> {
    fn drop(&mut self) {
        SCRIPT_HOOK.with(|hook| hook.set(None));
    }
}
struct ScriptHookActiveGuard;
impl Drop for ScriptHookActiveGuard {
    fn drop(&mut self) {
        SCRIPT_HOOK_ACTIVE.with(|active| active.set(false));
    }
}

/// Erased only inside the owner-local lexical replacement scope.
#[derive(Clone, Copy)]
pub(crate) struct ActiveScriptVm {
    host: *const c_void,
    frame: *mut FFrame,
    object: *mut c_void,
    function: *mut UFunction,
    #[cfg(any(test, feature = "script-reference"))]
    body_result: *mut c_void,
    script_base: *mut u8,
    script_length: usize,
    locals_base: *mut u8,
    locals_size: usize,
    parameter_size: usize,
}

#[cfg(any(test, feature = "script-reference"))]
struct ActiveScriptScope<'scope, 'owner> {
    host: &'scope VmHostState<'owner>,
    previous: Option<ActiveScriptVm>,
}

#[cfg(any(test, feature = "script-reference"))]
impl<'scope, 'owner> ActiveScriptScope<'scope, 'owner> {
    fn enter(host: &'scope VmHostState<'owner>, active: ActiveScriptVm) -> Self {
        Self { host, previous: host.access.replace_active_script_vm(Some(active)) }
    }

    fn mask(host: &'scope VmHostState<'owner>) -> Self {
        Self { host, previous: host.access.replace_active_script_vm(None) }
    }
}

#[cfg(any(test, feature = "script-reference"))]
impl Drop for ActiveScriptScope<'_, '_> {
    fn drop(&mut self) {
        self.host.access.replace_active_script_vm(self.previous);
    }
}

#[cfg(any(test, feature = "script-reference"))]
struct VmHostState<'a> {
    access: CoreAccess<'a>,
    /// The host's own reflected lvalue slots, used unless `shared_lvalues` is set.
    own_lvalues: crate::vm_variable::EngineLvalueStorage,
    /// The slots of the compiled caller whose call chain this host continues, or null.
    /// Valid for this host's lifetime: the compiled caller's `execute_compiled_script`
    /// scope outlives the synchronous call that created the host.
    shared_lvalues: *const crate::vm_variable::EngineLvalueStorage,
    assignment_sink: std::cell::UnsafeCell<[u8; 16]>,
}

#[cfg(any(test, feature = "script-reference"))]
impl VmHostState<'_> {
    /// The slots every interpreted frame run by this host reads and writes.
    #[inline]
    fn lvalues(&self) -> &crate::vm_variable::EngineLvalueStorage {
        // SAFETY: see `shared_lvalues`.
        unsafe { self.shared_lvalues.as_ref() }.unwrap_or(&self.own_lvalues)
    }
}

pub(crate) struct DirectStringStorage;

impl crate::vm_string::VmStringStorage for DirectStringStorage {
    type Error = RuntimeError;

    fn set(
        &self,
        slots: crate::array_storage::Hp2ArraySlots,
        count: i32,
        width: i32,
        tag: *const c_void,
    ) -> RuntimeResult<()> {
        let arrays = array_allocator();
        unsafe { crate::array_storage::set(slots, count, width, tag, arrays) }.map_err(array_error)
    }

    fn shrink(
        &self,
        slots: crate::array_storage::Hp2ArraySlots,
        width: i32,
        tag: *const c_void,
    ) -> RuntimeResult<()> {
        let arrays = array_allocator();
        unsafe { crate::array_storage::shrink(slots, width, tag, arrays) }.map_err(array_error)
    }

    fn checked_int_size(&self, bytes: usize) -> RuntimeResult<i32> {
        let arrays = array_allocator();
        let mut count = 0;
        let status = unsafe { (arrays.checked_int_size)(arrays.context, bytes, &mut count) };
        if status == 0 { Ok(count) } else { Err(array_error(status)) }
    }

    fn release(&self, slots: crate::array_storage::Hp2ArraySlots) -> RuntimeResult<()> {
        let arrays = array_allocator();
        unsafe { crate::array_storage::release(slots, arrays) }.map_err(array_error)
    }
}

#[cfg(any(test, feature = "script-reference"))]
struct DirectVariableStorage<'a, 'host, H: VmHost> {
    access: CoreAccess<'a>,
    frame: *mut FFrame,
    lvalues: &'a crate::vm_variable::EngineLvalueStorage,
    assignment_sink: *mut u8,
    vm: &'host VmExecutor<'host, H>,
}
