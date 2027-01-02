//! Immutable descriptors and frame helpers for canonical Rust VM natives.

use crate::core_access::{CoreAccess, RuntimeResult};
use crate::script_call::NativeCall;
use hp2_abi::engine::generated::{FFrame, UObject};
use std::ffi::c_void;
use std::fmt;

/// Rust handler for a canonical VM native. The receiver and frame belong to the supplied Core.
pub type CanonicalVmNative =
    for<'a> unsafe fn(CoreAccess<'a>, *mut UObject, *mut FFrame, *mut c_void) -> RuntimeResult<()>;

/// Result ABI of a registered raw native, including reflected invocations.
///
/// The descriptor must exactly match every write made by its handler. `Void`
/// handlers must accept a null result. `Plain` contains neither owning resources
/// nor object references. `Object` and
/// `String` use Core's existing reference and FString owners. A `Managed`
/// aggregate has a valid all-zero initial value; its visitor must enumerate
/// every live object slot and its destructor must release the value exactly
/// once, including after a partial handler error. Neither callback retains the
/// address or unwinds, and the visitor must not reenter. A reflected declaration
/// for the same handler must describe the same result ABI.
#[derive(Clone, Copy)]
pub enum VmNativeResult {
    Void,
    Plain {
        size: usize,
        align: usize,
    },
    Object,
    String,
    Managed {
        size: usize,
        align: usize,
        visit: for<'a> unsafe fn(
            CoreAccess<'a>,
            *mut c_void,
            &crate::object_archive::ObjectArchive<'_>,
        ) -> RuntimeResult<()>,
        destroy: for<'a> unsafe fn(CoreAccess<'a>, *mut c_void) -> RuntimeResult<()>,
    },
}

impl VmNativeResult {
    pub(crate) fn layout(self) -> RuntimeResult<Option<std::alloc::Layout>> {
        let (size, align) = match self {
            Self::Void => return Ok(None),
            Self::Plain { size, align } | Self::Managed { size, align, .. } => (size, align),
            Self::Object => (std::mem::size_of::<*mut UObject>(), std::mem::align_of::<*mut UObject>()),
            Self::String => (
                std::mem::size_of::<hp2_abi::engine::generated::TArrayRaw>(),
                std::mem::align_of::<hp2_abi::engine::generated::TArrayRaw>(),
            ),
        };
        if size == 0 {
            return Err(crate::core_access::RuntimeError::new("zero-sized raw native result"));
        }
        std::alloc::Layout::from_size_align(size, align)
            .map(Some)
            .map_err(|_| crate::core_access::RuntimeError::new("invalid raw native result layout"))
    }
}

/// Immutable identity and handler for an externally supplied canonical VM native.
#[derive(Clone, Copy)]
pub struct VmNativeSpec {
    /// Declaring native class name, without the `U` prefix.
    pub class_name: &'static str,
    /// Reflected function name.
    pub function_name: &'static str,
    /// Serialized native index, or `None` for name-resolved natives.
    pub native_index: Option<u16>,
    /// Canonical Rust implementation.
    pub handler: CanonicalVmNative,
    /// Exact result layout and ownership for raw native dispatch.
    pub result: VmNativeResult,
}

impl fmt::Debug for VmNativeSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:p}", self.handler as *const ())
    }
}

/// Frame-free Rust handler for a native declared by a reflected `UFunction`.
///
/// The call exposes only that function's validated parameter/return storage, the
/// caller's argument-presence flags and its out destinations. A handler reads
/// arguments through `NativeCall` accessors, applies its own defaults for absent
/// optional arguments, and writes outputs/returns through `NativeCall` setters.
/// The common owner performs ordered out copyback; a handler never evaluates
/// bytecode, reads an instruction pointer or touches an `FFrame`.
pub type FrameFreeNative = for<'owner, 'call> unsafe fn(
    CoreAccess<'owner>,
    *mut UObject,
    &mut NativeCall<'call>,
) -> RuntimeResult<()>;

/// Resolves one omitted optional argument at its omission point.
///
/// The owner invokes the hook in argument order, after every earlier argument expression
/// has been evaluated and before any later one (the original `P_GET_*_OPTX` order), with
/// the argument's ordinal among non-return parameters and its constructed parameter slot.
/// The hook writes the default in the property's storage representation. Presence stays
/// `false`; the handler may read the slot unconditionally.
pub type FrameFreeDefault =
    for<'owner> unsafe fn(CoreAccess<'owner>, *mut UObject, usize, *mut u8) -> RuntimeResult<()>;

/// Immutable identity and frame-free handler for a native function.
///
/// Identity fields follow [`VmNativeSpec`]. Registration is additive and per module;
/// see `CoreAccess::register_frame_free_natives`.
#[derive(Clone, Copy)]
pub struct FrameFreeNativeSpec {
    /// Declaring native class name, without the `U` prefix.
    pub class_name: &'static str,
    /// Reflected function name.
    pub function_name: &'static str,
    /// Serialized native index, or `None` for name-resolved natives.
    pub native_index: Option<u16>,
    /// Frame-free Rust implementation.
    pub handler: FrameFreeNative,
    /// Optional per-argument default resolver for omitted optionals; `None` leaves the slot zeroed.
    pub default_for: Option<FrameFreeDefault>,
}

/// Arguments a native writes through the caller's variable although the function does not
/// declare them `out` (by-reference struct parameters of the original natives).
///
/// Registered per module with `CoreAccess::register_frame_free_references`; the spec's own
/// literal is unchanged. `arguments` is a bit set of ordinals among non-return parameters.
/// The interpreted bridge captures each present one's caller lvalue exactly like a declared
/// out parameter (copy-in, then copyback after the handler, also after an error); a compiled
/// caller passes the destination via `NativeCall::new_with_references`. The reflected
/// `UFunction` flags are untouched.
#[derive(Clone, Copy)]
pub struct FrameFreeReference {
    /// A registered frame-free native.
    pub spec: &'static FrameFreeNativeSpec,
    /// Bit `n` marks argument ordinal `n` as a caller-lvalue reference.
    pub arguments: u64,
}

impl fmt::Debug for FrameFreeNativeSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.class_name, self.function_name)
    }
}

#[cfg(any(test, feature = "script-reference"))]
/// Evaluates one expression argument using the canonical VM and advances its frame.
///
/// # Safety
/// `frame` points to a live canonical frame. `result` satisfies the next expression's
/// result layout and remains live for synchronous script reentry.
pub unsafe fn step_argument(
    access: CoreAccess<'_>,
    frame: *mut FFrame,
    result: *mut c_void,
) -> RuntimeResult<()> {
    unsafe { access.vm_step_argument(frame, result) }
}

#[cfg(any(test, feature = "script-reference"))]
/// Evaluates one reference argument and returns its live lvalue address, falling back to
/// `scratch` when the expression is a value rather than an addressable variable.
///
/// # Safety
/// `frame` points to a live canonical frame and `scratch` satisfies the argument layout.
pub unsafe fn step_argument_out(
    access: CoreAccess<'_>,
    frame: *mut FFrame,
    scratch: *mut c_void,
) -> RuntimeResult<*mut c_void> {
    unsafe { access.vm_step_argument_out(frame, scratch) }
}

#[cfg(any(test, feature = "script-reference"))]
/// Consumes the function-parameter terminator and verifies that native arguments are complete.
///
/// # Safety
/// `frame` must point to a live canonical VM frame at the first unconsumed argument.
pub unsafe fn finish_arguments(access: CoreAccess<'_>, frame: *mut FFrame) -> RuntimeResult<()> {
    unsafe { access.vm_finish_arguments(frame) }
}

/// Applies native FFrame::Logf formatting, suppression, and strict-mode errors.
///
/// # Safety
/// `frame`, its object/node, and its code position are live canonical VM records.
pub unsafe fn log_frame(access: CoreAccess<'_>, frame: *mut FFrame, message: &[u32]) -> RuntimeResult<()> {
    crate::core_vm::log_frame(access, frame, "Log", message)
}

/// Applies FFrame::Log suppression and serialization without Logf's input clipping.
///
/// # Safety
/// `frame`, its object/node, and its code position are live canonical VM records.
pub unsafe fn log_frame_message(
    access: CoreAccess<'_>,
    frame: *mut FFrame,
    message: &[u32],
) -> RuntimeResult<()> {
    crate::core_vm::log_frame_message(access, frame, "Log", message)
}

#[cfg(any(test, feature = "script-reference"))]
/// Runs source native foreach control after the argument terminator.
///
/// # Safety
/// `frame` and its bytecode remain live. Selection may reenter script, but retains no VM
/// scratch pointers. The selector must write null to its out argument on exhaustion.
pub unsafe fn run_iterator(
    access: CoreAccess<'_>,
    frame: *mut FFrame,
    get_next: impl FnMut() -> RuntimeResult<bool>,
) -> RuntimeResult<()> {
    unsafe { crate::core_vm::run_native_iterator(access, frame, get_next) }
}
