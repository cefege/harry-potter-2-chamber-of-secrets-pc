//! Runtime support for ahead-of-time translated script bodies (`Build/script_aot.py`).
//!
//! The generated crate compiles frozen retail bytecode into ordinary Rust; every operation whose
//! behavior is not plain arithmetic is delegated here so that it keeps the interpreter's
//! evaluation order, warnings (text and bytecode offset), zero-fill rules, argument marshalling,
//! rooting and error propagation. Nothing in this module reads bytecode or executes a frame.
//!
//! Offsets passed to the diagnostic helpers are the original bytecode offsets at which the
//! interpreter's code pointer stood when it reported; the translator computes them from the
//! decoded token tree.

use crate::canonical_vm_native::FrameFreeNativeSpec;
use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::name_owner::FindName;
use crate::property_value::Hp2ValueOperation;
use crate::script_binding;
use crate::script_binding::{ScriptFieldDescriptor, ScriptSignature};
use crate::script_call::{CallStorage, CallValue, IterationHost, NativeCall, NativeCaller, OutDestination};
use hp2_abi::FVector;
use hp2_abi::engine::generated::{TArrayRaw, UClass, UField, UFunction, UObject, UProperty, UStruct};
use std::mem::MaybeUninit;
use std::ptr;

pub use crate::math::FRotator;

const CPF_PARM: u64 = 0x80;
const CPF_OUT_PARM: u64 = 0x100;
const CPF_RETURN_PARM: u64 = 0x400;
const CPF_SKIP_PARM: u64 = 0x2000;
const FUNC_NATIVE: u32 = 0x400;

/// A resolved lvalue: the address the interpreter's lvalue slot would hold, the property name it
/// would report in an "Accessed None" warning, and the bit mask when the property is a packed bool.
#[derive(Clone, Copy, Debug)]
pub struct Lv {
    pub addr: *mut u8,
    pub name: &'static str,
    pub mask: u32,
}

impl Lv {
    /// The interpreter's null lvalue (a variable reached through `None`, or a non-variable).
    pub const NONE: Lv = Lv { addr: ptr::null_mut(), name: "", mask: 0 };

    #[inline]
    #[must_use]
    pub fn at(addr: *mut u8, name: &'static str) -> Lv {
        Lv { addr, name, mask: 0 }
    }
}

/// Call-site scratch storage: 16-byte aligned, as the interpreter's result blocks were.
#[repr(C, align(16))]
struct Stack<const N: usize>(#[allow(dead_code)] [u8; N]);

/// A resolved callee: the function the interpreter would have called and its reflected ABI.
#[derive(Clone, Copy)]
pub struct Callee {
    pub function: *mut UFunction,
    signature: &'static ScriptSignature,
    argument_count: usize,
    spec: Option<&'static FrameFreeNativeSpec>,
}

/// The kind of argument slot a call site writes, checked against the callee's reflected property.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Slot {
    Byte,
    Int,
    Float,
    Bool,
    Name,
    Object,
    Str,
    Vector,
    Rotator,
    Pod,
    Struct,
}

fn slot_matches(slot: Slot, field: &ScriptFieldDescriptor) -> bool {
    match slot {
        Slot::Byte => field.kind == "Core.ByteProperty" && field.element_size == 1,
        Slot::Int => field.kind == "Core.IntProperty",
        Slot::Float => field.kind == "Core.FloatProperty",
        Slot::Bool => field.kind == "Core.BoolProperty",
        Slot::Name => field.kind == "Core.NameProperty",
        Slot::Object => field.kind == "Core.ObjectProperty" || field.kind == "Core.ClassProperty",
        Slot::Str => field.kind == "Core.StrProperty",
        Slot::Vector => field.type_identity.is_some_and(|id| id.eq_ignore_ascii_case("Core.Object.Vector")),
        Slot::Rotator => field.type_identity.is_some_and(|id| id.eq_ignore_ascii_case("Core.Object.Rotator")),
        Slot::Pod | Slot::Struct => field.kind == "Core.StructProperty",
    }
}

/// Argument writer for one call: evaluates into the callee's constructed parameter block.
pub struct Args<'x> {
    access: CoreAccess<'x>,
    object: *mut UObject,
    callee: Callee,
    params: *mut u8,
    presence: [bool; MAX_ARGUMENTS],
    count: usize,
    outs: [OutDestination; MAX_ARGUMENTS],
    out_count: usize,
    reference_mask: u64,
    /// The callee's declared fields; the ordinal-th non-return parameter is found by scanning.
    fields: &'static [ScriptFieldDescriptor],
}

/// The most arguments one call can carry (an UnrealScript function declares at most 15 parameters).
const MAX_ARGUMENTS: usize = 16;

impl Args<'_> {
    fn param(&self, ordinal: usize) -> Option<&'static ScriptFieldDescriptor> {
        self.fields
            .iter()
            .filter(|field| {
                field.property_flags & CPF_PARM != 0 && field.property_flags & CPF_RETURN_PARM == 0
            })
            .nth(ordinal)
    }

    fn mark(&mut self, present: bool) -> RuntimeResult<()> {
        let slot = self
            .presence
            .get_mut(self.count)
            .ok_or_else(|| RuntimeError::new("AOT call has more arguments than a call can carry"))?;
        *slot = present;
        self.count += 1;
        Ok(())
    }

    fn next_field(&self, slot: Slot) -> RuntimeResult<&'static ScriptFieldDescriptor> {
        let field = self
            .param(self.count)
            .ok_or_else(|| RuntimeError::new("AOT call has more arguments than the callee declares"))?;
        if !slot_matches(slot, field) {
            return Err(RuntimeError::new("AOT call argument kind does not match the callee parameter")
                .with_context(field.identity));
        }
        Ok(field)
    }

    fn address(&self, field: &ScriptFieldDescriptor) -> *mut u8 {
        // SAFETY: parameter offsets lie inside the block validated by the callee signature.
        unsafe { self.params.add(field.offset) }
    }

    /// Writes an argument by value through `write` (a raw store into the parameter slot).
    ///
    /// # Safety
    /// `write` stores a value of the reflected property type.
    pub unsafe fn value(
        &mut self,
        slot: Slot,
        write: impl FnOnce(*mut u8, &ScriptFieldDescriptor),
    ) -> RuntimeResult<()> {
        let field = self.next_field(slot)?;
        if field.property_flags & CPF_OUT_PARM != 0 {
            return Err(RuntimeError::new("AOT call passes a value for an out parameter")
                .with_context(field.identity));
        }
        write(self.address(field), field);
        self.mark(true)
    }

    /// # Safety
    /// As [`Args::value`].
    pub unsafe fn byte(&mut self, value: u8) -> RuntimeResult<()> {
        unsafe { self.value(Slot::Byte, |slot, _| slot.write_unaligned(value)) }
    }
    /// # Safety
    /// As [`Args::value`].
    pub unsafe fn int(&mut self, value: i32) -> RuntimeResult<()> {
        unsafe { self.value(Slot::Int, |slot, _| slot.cast::<i32>().write_unaligned(value)) }
    }
    /// # Safety
    /// As [`Args::value`].
    pub unsafe fn float(&mut self, value: f32) -> RuntimeResult<()> {
        unsafe { self.value(Slot::Float, |slot, _| slot.cast::<f32>().write_unaligned(value)) }
    }
    /// # Safety
    /// As [`Args::value`].
    pub unsafe fn boolean(&mut self, value: bool) -> RuntimeResult<()> {
        unsafe {
            self.value(Slot::Bool, |slot, field| {
                let word = slot.cast::<u32>().read_unaligned();
                slot.cast::<u32>()
                    .write_unaligned((word & !field.bit_mask) | if value { field.bit_mask } else { 0 });
            })
        }
    }
    /// # Safety
    /// `value` is a live name index.
    pub unsafe fn name(&mut self, value: i32) -> RuntimeResult<()> {
        unsafe { self.value(Slot::Name, |slot, _| slot.cast::<i32>().write_unaligned(value)) }
    }
    /// # Safety
    /// `value` is null or a live property-compatible object.
    pub unsafe fn object(&mut self, value: *mut UObject) -> RuntimeResult<()> {
        unsafe { self.value(Slot::Object, |slot, _| slot.cast::<*mut UObject>().write_unaligned(value)) }
    }
    /// An FString argument as its exact raw image (`image.len()` is the FString's element
    /// count: a constant `""` is the empty image, every other value ends in its NUL).
    ///
    /// # Safety
    /// The slot is a constructed FString.
    pub unsafe fn string(&mut self, image: &[u32]) -> RuntimeResult<()> {
        let field = self.next_field(Slot::Str)?;
        unsafe {
            wr_str(self.address(field), image)?;
        }
        self.mark(true)
    }
    /// # Safety
    /// As [`Args::value`].
    pub unsafe fn vector(&mut self, value: FVector) -> RuntimeResult<()> {
        unsafe { self.value(Slot::Vector, |slot, _| slot.cast::<FVector>().write_unaligned(value)) }
    }
    /// # Safety
    /// As [`Args::value`].
    pub unsafe fn rotator(&mut self, value: FRotator) -> RuntimeResult<()> {
        unsafe { self.value(Slot::Rotator, |slot, _| slot.cast::<FRotator>().write_unaligned(value)) }
    }
    /// A plain-data struct argument given as its raw bytes.
    ///
    /// # Safety
    /// The struct has no managed members and `bytes` is exactly its value.
    pub unsafe fn pod(&mut self, bytes: &[u8]) -> RuntimeResult<()> {
        let field = self.next_field(Slot::Pod)?;
        if field.element_size != bytes.len() {
            return Err(RuntimeError::new("AOT struct argument size mismatch").with_context(field.identity));
        }
        // SAFETY: the slot spans `element_size` bytes of the parameter block.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), self.address(field), bytes.len());
        }
        self.mark(true)
    }

    /// The callee's `ordinal`-th non-return parameter property (the live reflected record).
    unsafe fn param_property(&self, ordinal: usize) -> RuntimeResult<*mut UProperty> {
        let mut field = unsafe { (*self.callee.function.cast::<UStruct>()).children.cast::<UField>() };
        let mut remaining = ordinal;
        while !field.is_null() {
            if script_binding::is_property(unsafe { self.access.record_kind(field.cast())? }) {
                let property = field.cast::<UProperty>();
                if u64::from(unsafe { (*property).property_flags }) & (CPF_PARM | CPF_RETURN_PARM) == CPF_PARM
                {
                    if remaining == 0 {
                        return Ok(property);
                    }
                    remaining -= 1;
                }
            }
            field = unsafe { (*field).next.cast() };
        }
        Err(RuntimeError::new("AOT call argument has no reflected parameter"))
    }

    /// A struct with managed members passed by value from a caller variable. The parameter
    /// slot is already constructed, so the reflected copy releases and replaces its members as
    /// the interpreter's evaluation into the slot did; a null source (a variable reached
    /// through `None`) leaves the zero value the slot was constructed with.
    ///
    /// # Safety
    /// `source` is the lvalue of a variable of exactly the parameter's struct type.
    pub unsafe fn managed(&mut self, source: Lv) -> RuntimeResult<()> {
        let ordinal = self.count;
        let field = self.next_field(Slot::Struct)?;
        if field.property_flags & CPF_OUT_PARM != 0 {
            return Err(RuntimeError::new("AOT call passes a value for an out parameter")
                .with_context(field.identity));
        }
        if !source.addr.is_null() {
            let property = unsafe { self.param_property(ordinal)? };
            // SAFETY: both addresses are live, constructed storage of the same struct type.
            unsafe {
                self.access.property_value(
                    Hp2ValueOperation::ValueCopyComplete,
                    property,
                    self.address(field).cast(),
                    source.addr.cast(),
                    0,
                    None,
                )?;
            }
        }
        self.mark(true)
    }

    /// An omitted optional argument. A native resolves its receiver default now, at the
    /// argument's own position, as the interpreter did.
    ///
    /// # Safety
    /// Called once per omitted ordinal, in order.
    pub unsafe fn omit(&mut self) -> RuntimeResult<()> {
        let ordinal = self.count;
        let field = self
            .param(ordinal)
            .ok_or_else(|| RuntimeError::new("AOT call has more arguments than the callee declares"))?;
        self.mark(false)?;
        // A by-reference native operand is evaluated as an lvalue, which resolves no default.
        if ordinal < 64 && self.reference_mask & (1 << ordinal) != 0 {
            return Ok(());
        }
        if let Some(hook) = self.callee.spec.and_then(|spec| spec.default_for) {
            // SAFETY: the slot is the constructed parameter slot of this ordinal.
            unsafe {
                hook(self.access, self.object, ordinal, self.address(field))?;
            }
        }
        Ok(())
    }

    /// An omitted `out` argument. The interpreter's reference evaluation of a missing operand
    /// yields the parameter's own slot as its lvalue: nothing is copied in or back and no
    /// native default is resolved (that applies to by-value optionals only).
    ///
    /// # Safety
    /// Called once per omitted ordinal, in order.
    pub unsafe fn omit_out(&mut self) -> RuntimeResult<()> {
        self.param(self.count)
            .ok_or_else(|| RuntimeError::new("AOT call has more arguments than the callee declares"))?;
        self.mark(false)
    }

    /// An argument passed by reference (`out`, or a native's by-reference operand).
    ///
    /// Copies the caller's current value in unless the parameter is `skip`, and records the
    /// destination for copyback. A null lvalue falls back to the parameter slot, as the
    /// interpreter's scratch did.
    ///
    /// # Safety
    /// `lvalue` was produced by this frame's lvalue helpers for the matching property type.
    pub unsafe fn out(&mut self, slot: Slot, lvalue: Lv) -> RuntimeResult<()> {
        let ordinal = self.count;
        let field = self.next_field(slot)?;
        let by_reference = ordinal < 64 && self.reference_mask & (1 << ordinal) != 0;
        if field.property_flags & CPF_OUT_PARM == 0 && !by_reference {
            return Err(RuntimeError::new("AOT call passes an lvalue for a by-value parameter")
                .with_context(field.identity));
        }
        self.mark(true)?;
        if lvalue.addr.is_null() {
            return Ok(());
        }
        let destination = self.address(field);
        let is_bool = field.kind == "Core.BoolProperty";
        if is_bool && lvalue.mask == 0 {
            return Err(RuntimeError::new("Boolean out parameter is not a boolean lvalue"));
        }
        if field.property_flags & CPF_SKIP_PARM == 0 {
            // SAFETY: both addresses are live typed storage of this property.
            unsafe {
                if is_bool {
                    let value = lvalue.addr.cast::<u32>().read_unaligned() & lvalue.mask != 0;
                    let word = destination.cast::<u32>().read_unaligned();
                    destination
                        .cast::<u32>()
                        .write_unaligned((word & !field.bit_mask) | if value { field.bit_mask } else { 0 });
                } else if field.kind == "Core.StrProperty" {
                    self.access.copy_owned_fstring(destination.cast(), lvalue.addr.cast::<TArrayRaw>())?;
                } else if slot == Slot::Struct {
                    let property = self.param_property(ordinal)?;
                    self.access.property_value(
                        Hp2ValueOperation::ValueCopyComplete,
                        property,
                        destination.cast(),
                        lvalue.addr.cast(),
                        0,
                        None,
                    )?;
                } else if field.kind == "Core.ArrayProperty" {
                    return Err(RuntimeError::new("AOT dynamic-array out arguments are not supported"));
                } else {
                    ptr::copy_nonoverlapping(lvalue.addr, destination, field.element_size * field.array_dim);
                }
            }
        }
        self.outs[self.out_count] = OutDestination {
            argument: ordinal,
            storage: CallStorage { address: lvalue.addr, len: field.element_size * field.array_dim },
            bit_mask: if is_bool { lvalue.mask } else { 0 },
        };
        self.out_count += 1;
        Ok(())
    }
}

/// The inline cast opcodes' scalar conversions, shared with the interpreter's kernels.
pub mod cv {
    use crate::math::FRotator;
    use hp2_abi::FVector;
    use std::ffi::c_void;

    /// `ByteToInt`.
    #[must_use]
    pub fn byte_to_int(value: u8) -> i32 {
        crate::vm_convert::byte_to_int(value)
    }
    /// `ByteToBool`.
    #[must_use]
    pub fn byte_to_bool(value: u8) -> bool {
        crate::vm_convert::byte_to_bool(value) != 0
    }
    /// `ByteToFloat`.
    #[must_use]
    pub fn byte_to_float(value: u8) -> f32 {
        crate::vm_convert::byte_to_float(value)
    }
    /// `IntToByte`.
    #[must_use]
    pub fn int_to_byte(value: i32) -> u8 {
        crate::vm_convert::int_to_byte(value)
    }
    /// `IntToBool`.
    #[must_use]
    pub fn int_to_bool(value: i32) -> bool {
        crate::vm_convert::int_to_bool(value) != 0
    }
    /// `IntToFloat`.
    #[must_use]
    pub fn int_to_float(value: i32) -> f32 {
        crate::vm_convert::int_to_float(value)
    }
    /// `BoolToByte`.
    #[must_use]
    pub fn bool_to_byte(value: bool) -> u8 {
        crate::vm_convert::bool_to_byte(u32::from(value))
    }
    /// `BoolToInt`.
    #[must_use]
    pub fn bool_to_int(value: bool) -> i32 {
        crate::vm_convert::bool_to_int(u32::from(value))
    }
    /// `BoolToFloat`.
    #[must_use]
    pub fn bool_to_float(value: bool) -> f32 {
        crate::vm_convert::bool_to_float(u32::from(value))
    }
    /// `FloatToByte`.
    #[must_use]
    pub fn float_to_byte(value: f32) -> u8 {
        crate::vm_convert::float_to_byte(value)
    }
    /// `FloatToInt`.
    #[must_use]
    pub fn float_to_int(value: f32) -> i32 {
        crate::vm_convert::float_to_int(value)
    }
    /// `FloatToBool`.
    #[must_use]
    pub fn float_to_bool(value: f32) -> bool {
        crate::vm_convert::float_to_bool(value) != 0
    }
    /// `ObjectToBool`.
    #[must_use]
    pub fn object_to_bool(value: *mut hp2_abi::engine::generated::UObject) -> bool {
        crate::vm_convert::object_to_bool(value.cast::<c_void>()) != 0
    }
    /// `VectorToBool`.
    #[must_use]
    pub fn vector_to_bool(value: FVector) -> bool {
        crate::vm_convert::vector_to_bool(value) != 0
    }
    /// `RotatorToBool`.
    #[must_use]
    pub fn rotator_to_bool(value: FRotator) -> bool {
        crate::vm_convert::rotator_to_bool(value) != 0
    }
}

/// Source-position and caller metadata for a statically selected execution scope.
pub trait Scope {
    /// Original numeric offsets for functions, exact semantic continuations for states.
    type Position: Copy;
    /// Publishes an observable position when needed and returns the current caller metadata.
    fn caller(&self, object: *mut UObject, position: Self::Position) -> RuntimeResult<NativeCaller>;
}

/// Function-only parameter, local and return storage borrowed from its call owner.
pub struct FunctionScope<'a, 'c> {
    function: *mut UFunction,
    base: *mut u8,
    call: &'a mut NativeCall<'c>,
}

impl Scope for FunctionScope<'_, '_> {
    type Position = u32;
    #[inline]
    fn caller(&self, object: *mut UObject, position: u32) -> RuntimeResult<NativeCaller> {
        Ok(NativeCaller { object, node: self.function.cast(), offset: position })
    }
}

/// A real state statement scope; it has no function activation or parameter storage.
pub struct StateScope<'a> {
    context: &'a crate::script_state_runtime::StateContext,
}

impl Scope for StateScope<'_> {
    type Position = &'static crate::script_state_runtime::NativeStateContinuation;
    #[inline]
    fn caller(&self, object: *mut UObject, position: Self::Position) -> RuntimeResult<NativeCaller> {
        self.context.call_site(object, position)
    }
}

/// Borrowed expression/call execution over function or state ownership.
pub struct Frame<'a, C: Scope> {
    pub access: CoreAccess<'a>,
    pub object: *mut UObject,
    context: C,
    /// The interpreter's lvalue slots for this call chain: shared with the interpreted and
    /// compiled frames above and below this one, so a warning names the property evaluated most
    /// recently anywhere in the chain, as the interpreter's single slot does.
    slots: &'a crate::vm_variable::EngineLvalueStorage,
}

/// Raw unaligned read of a script value.
///
/// # Safety
/// `address` is readable for `size_of::<T>()` bytes.
#[inline]
pub unsafe fn rd<T: Copy>(address: *const u8) -> T {
    unsafe { address.cast::<T>().read_unaligned() }
}

/// Raw unaligned write of a script value.
///
/// # Safety
/// `address` is writable for `size_of::<T>()` bytes holding a value of that type.
#[inline]
pub unsafe fn wr<T: Copy>(address: *mut u8, value: T) {
    unsafe { address.cast::<T>().write_unaligned(value) }
}

/// A packed bool read; a null address reads false.
///
/// # Safety
/// `address` is null or a packed-bool word.
#[inline]
pub unsafe fn rd_bool(address: *const u8, mask: u32) -> bool {
    !address.is_null() && unsafe { address.cast::<u32>().read_unaligned() } & mask != 0
}

/// A packed bool write.
///
/// # Safety
/// `address` is a packed-bool word.
#[inline]
pub unsafe fn wr_bool(address: *mut u8, mask: u32, value: bool) {
    unsafe {
        let word = address.cast::<u32>().read_unaligned();
        address.cast::<u32>().write_unaligned(if value { word | mask } else { word & !mask });
    }
}

/// Copies an FString's exact raw image: `num` units, so a constant `""` (num 0) is empty and a
/// computed empty string (num 1) is its lone NUL.
///
/// # Safety
/// `address` holds a constructed FString.
pub unsafe fn rd_str(address: *const u8) -> Vec<u32> {
    let header = unsafe { address.cast::<TArrayRaw>().read_unaligned() };
    if header.num <= 0 || header.data.is_null() {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(header.data.cast::<u32>(), header.num as usize) }.to_vec()
}

/// Replaces a constructed FString's contents with an exact raw image, as the interpreter's
/// FString assignment does: the element count is the image length.
///
/// # Safety
/// `address` holds a constructed FString; `image` does not alias its storage.
pub unsafe fn wr_str(address: *mut u8, image: &[u32]) -> RuntimeResult<()> {
    let mut source = TArrayRaw {
        data: image.as_ptr().cast_mut().cast(),
        num: image.len() as i32,
        max: image.len() as i32,
    };
    // SAFETY: both headers are live FString storage; the source is a read-only snapshot.
    unsafe {
        crate::string_storage::assign_with_allocator(
            crate::vm_string::slots(address.cast()),
            Some(crate::vm_string::slots(&raw mut source)),
            ptr::null(),
            false,
            crate::array_storage::system_allocator(),
            ptr::null(),
        )
    }
    .map_err(|_| RuntimeError::new("Unable to copy FString"))
}

/// The text of an exact FString image: the units before its first NUL.
#[must_use]
pub fn text_of(image: &[u32]) -> &[u32] {
    &image[..image.iter().position(|&unit| unit == 0).unwrap_or(image.len())]
}

/// The exact image the interpreter's `write_string` leaves: text up to its first NUL plus the
/// NUL, so a computed empty string has one element.
#[must_use]
pub fn computed(mut text: Vec<u32>) -> Vec<u32> {
    text.truncate(text.iter().position(|&unit| unit == 0).unwrap_or(text.len()));
    text.push(0);
    text
}

/// A NUL-terminated TCHAR copy of script text for the CRT-backed parsers.
fn tchars(text: &[u32]) -> Vec<crate::ansi::Tchar> {
    let mut units: Vec<crate::ansi::Tchar> =
        text_of(text).iter().map(|&unit| unit as crate::ansi::Tchar).collect();
    units.push(0);
    units
}

/// The published ANSI conversion services, initialized on first use as the VM does.
fn ansi_services() -> RuntimeResult<crate::ansi::PublishedAnsi> {
    // SAFETY: serialized on the engine thread, as the interpreter's string conversions are.
    match unsafe { crate::ansi::published_services() } {
        Ok(services) => Ok(services),
        Err(_) => {
            unsafe {
                crate::ansi::initialize_os_services();
            }
            unsafe { crate::ansi::published_services() }.map_err(|status| {
                RuntimeError::new("Core ANSI conversion services are unavailable")
                    .with_context(&status.to_string())
            })
        }
    }
}

/// `Switch` selector comparison: the first `width` bytes of both values, each zero-extended, as
/// the interpreter compares its 256-byte selector and candidate buffers.
#[must_use]
pub fn switch_eq(selector: &[u8], candidate: &[u8], width: usize) -> bool {
    (0..width)
        .all(|index| selector.get(index).copied().unwrap_or(0) == candidate.get(index).copied().unwrap_or(0))
}

/// UTF-32 text of an ASCII literal, for diagnostics.
fn wide(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).collect()
}

impl<'a, C: Scope> Frame<'a, C> {
    /// Emits a script diagnostic at an original bytecode offset.
    ///
    /// # Safety
    /// The frame's object and code owner are live.
    pub unsafe fn log(&self, offset: C::Position, event: &str, text: &[u32]) -> RuntimeResult<()> {
        let caller = self.context.caller(self.object, offset)?;
        unsafe { self.access.log_script(caller.object, caller.node, caller.offset, event, text) }
    }

    /// A script error is an `Err`; it carries no bytecode state.
    #[must_use]
    pub fn error(&self, text: &str) -> RuntimeError {
        RuntimeError::new(text)
    }

    /// Adds the dispatch-selected diagnostic for a lowered operand.
    ///
    /// Declared native invocation already decorates execution failures, so it
    /// must not be wrapped a second time by generated code.
    #[must_use]
    pub fn operand_error(&self, opcode: u32, error: RuntimeError) -> RuntimeError {
        use crate::object_owner::CanonicalNativeBinding;
        let index = u16::try_from(opcode).ok();
        let core_native = if matches!(opcode, 130 | 132) {
            None
        } else {
            index.and_then(|index| self.access.core_frame_free_native_by_index(index))
        };
        let native = if let Some(spec) = core_native {
            CanonicalNativeBinding::FrameFree(spec)
        } else if let Some(entry) = crate::core_native_catalog::by_opcode(opcode as i32) {
            CanonicalNativeBinding::Core(entry.native)
        } else if let Some(spec) = index.and_then(|index| self.access.frame_free_native_by_index(index)) {
            CanonicalNativeBinding::FrameFree(spec)
        } else if let Some(spec) = self
            .access
            .vm_natives()
            .unwrap_or(&[])
            .iter()
            .find(|spec| spec.native_index.map(u32::from) == Some(opcode))
        {
            CanonicalNativeBinding::External(spec)
        } else {
            // A resolver failure occurs before native dispatch.
            return error;
        };
        error.with_context(&crate::vm_owner::native_error_context(native, opcode))
    }

    fn native_call_error(&self, callee: Callee, opcode: u32, error: RuntimeError) -> RuntimeError {
        if let Some(spec) = callee.spec {
            error.with_context(&crate::vm_owner::native_error_context(
                crate::object_owner::CanonicalNativeBinding::FrameFree(spec),
                opcode,
            ))
        } else {
            error
        }
    }

    /// A failed `assert`: the line, the Assert native and the interpreter step it ran in.
    #[must_use]
    pub fn assertion_failed(&self, line: &str) -> RuntimeError {
        RuntimeError::new("Script assertion failed")
            .with_context(line)
            .with_context("Core native Core(intUObjectexecAssert) (9)")
            .with_context("stepping Core VM bytecode")
    }

    /// "Accessed None: <property>" for a context whose receiver evaluated to `None`.
    ///
    /// # Safety
    /// As [`Frame::log`].
    pub unsafe fn none_context(&self, offset: C::Position) -> RuntimeResult<()> {
        let mut text = wide("Accessed None: ");
        text.extend(self.access.recorded_lvalue_text(self.slots)?);
        unsafe { self.log(offset, "Log", &text) }
    }

    /// Records the property the interpreter's lvalue slot would now hold.
    #[inline]
    pub fn note(&self, name: &'static str) {
        self.slots.note(name);
    }

    /// An lvalue of the named property; also records the slot the way the interpreter does.
    #[inline]
    #[must_use]
    pub fn lv(&self, addr: *mut u8, name: &'static str, mask: u32) -> Lv {
        self.slots.note(name);
        Lv { addr, name, mask }
    }

    /// "Accessed null class context".
    ///
    /// # Safety
    /// As [`Frame::log`].
    pub unsafe fn none_class(&self, offset: C::Position) -> RuntimeResult<()> {
        unsafe { self.log(offset, "Log", &wide("Accessed null class context")) }
    }

    /// "Attempt to assigned variable through None" (the interpreter's `ScriptWarning` event).
    ///
    /// # Safety
    /// As [`Frame::log`].
    pub unsafe fn assign_none(&self, offset: C::Position) -> RuntimeResult<()> {
        unsafe { self.log(offset, "ScriptWarning", &wide("Attempt to assigned variable through None")) }
    }

    /// "Invalid bool property value".
    ///
    /// # Safety
    /// As [`Frame::log`].
    pub unsafe fn invalid_bool(&self) -> RuntimeResult<()> {
        self.access.emit_warning(&wide("Invalid bool property value"))
    }

    unsafe fn bounds(&self, offset: C::Position, index: i32, count: i32) -> RuntimeResult<()> {
        let mut text = wide("Accessed array out of bounds (");
        text.extend(crate::core_vm::formatted_vm_number(|buffer| crate::ansi::format_int(index, buffer)));
        text.push(u32::from(b'/'));
        text.extend(crate::core_vm::formatted_vm_number(|buffer| crate::ansi::format_int(count, buffer)));
        text.push(u32::from(b')'));
        unsafe { self.log(offset, "Log", &text) }
    }

    /// A field of `object` (the executing object or a `Context` receiver) by layout offset.
    #[inline]
    #[must_use]
    pub fn field_of(&self, object: *mut UObject, offset: usize) -> *mut u8 {
        // SAFETY: offsets come from the reflected layout of the object's static class.
        unsafe { object.cast::<u8>().add(offset) }
    }

    /// The address of a class-default field of `object`'s class.
    ///
    /// # Safety
    /// `object` is live.
    pub unsafe fn default_of(&self, object: *mut UObject, offset: usize) -> RuntimeResult<*mut u8> {
        let class = unsafe { (*object).class.cast::<hp2_abi::engine::generated::UClass>() };
        let defaults = unsafe { self.access.default_object(class)? };
        Ok(defaults.cast::<u8>().wrapping_add(offset))
    }

    /// The default object of a class value (`ClassContext`).
    ///
    /// # Safety
    /// `class` is a live class.
    pub unsafe fn class_default(&self, class: *mut UObject) -> RuntimeResult<*mut UObject> {
        unsafe { self.access.default_object(class.cast()) }.map(|object| object.cast())
    }

    /// Indexed element of a fixed array lvalue: warns and clamps on a bad index.
    ///
    /// # Safety
    /// `array` is the array's lvalue (or [`Lv::NONE`]).
    pub unsafe fn element(
        &self,
        offset: C::Position,
        array: Lv,
        index: i32,
        dim: i32,
        size: i32,
    ) -> RuntimeResult<Lv> {
        if array.addr.is_null() {
            return Ok(array);
        }
        let mut index = index;
        if index >= dim || index < 0 {
            unsafe {
                self.bounds(offset, index, dim)?;
            }
            let maximum = dim.wrapping_sub(1);
            index = if index < 0 {
                0
            } else if index < maximum {
                index
            } else {
                maximum
            };
        }
        // SAFETY: the clamped element lies within the fixed array.
        Ok(Lv { addr: unsafe { array.addr.offset(index.wrapping_mul(size) as isize) }, ..array })
    }

    /// Indexed element of a dynamic array lvalue: a negative index warns and reads element 0;
    /// an index past the end grows the array.
    ///
    /// # Safety
    /// `array` is a dynamic array's lvalue (or [`Lv::NONE`]); `size` is its element size.
    pub unsafe fn dyn_element(
        &self,
        offset: C::Position,
        array: Lv,
        index: i32,
        size: i32,
    ) -> RuntimeResult<Lv> {
        if array.addr.is_null() {
            return Ok(array);
        }
        let header = array.addr.cast::<TArrayRaw>();
        let mut index = index;
        if index < 0 {
            unsafe {
                self.bounds(offset, index, (*header).num)?;
            }
            index = 0;
        } else if index >= unsafe { (*header).num } {
            if size <= 0 {
                return Err(RuntimeError::new("Invalid dynamic array growth"));
            }
            let count = index.wrapping_add(1).wrapping_sub(unsafe { (*header).num });
            let slots = unsafe { crate::vm_string::slots(header) };
            unsafe {
                crate::array_storage::add(
                    slots,
                    count,
                    size,
                    c"CoreVmArray".as_ptr().cast(),
                    crate::array_storage::system_allocator(),
                )
            }
            .map_err(|status| {
                RuntimeError::new("Core VM array operation failed").with_context(&status.to_string())
            })?;
        }
        Ok(Lv {
            // SAFETY: the index is now within the array's storage.
            addr: unsafe { (*header).data.cast::<u8>().offset(index.wrapping_mul(size) as isize) },
            ..array
        })
    }

    /// `DynArrayCount` of a dynamic array lvalue; zero for a null lvalue.
    ///
    /// # Safety
    /// `array` is a dynamic array's lvalue (or [`Lv::NONE`]).
    #[must_use]
    pub unsafe fn dyn_len(&self, array: Lv) -> i32 {
        if array.addr.is_null() { 0 } else { unsafe { (*array.addr.cast::<TArrayRaw>()).num } }
    }

    /// Name text of an interned name for a constant.
    ///
    /// # Errors
    /// Fails if the name was never loaded.
    pub fn name_const(&self, text: &str) -> RuntimeResult<i32> {
        self.access.intern_str(text, FindName::Find)
    }

    /// A loaded object or class by canonical path; null when the path is not loaded.
    ///
    /// # Safety
    /// Reads canonical object tables only.
    pub unsafe fn object_const(&self, path: &str) -> RuntimeResult<*mut UObject> {
        // Paths are short ASCII: widen on the stack, spilling only for an unusually long one.
        let mut stack = [0u32; 160];
        let spill: Vec<u32>;
        let units: &[u32] = if path.len() <= stack.len() {
            for (slot, byte) in stack.iter_mut().zip(path.chars()) {
                *slot = u32::from(byte);
            }
            &stack[..path.chars().count()]
        } else {
            spill = wide(path);
            &spill
        };
        Ok(unsafe { self.access.find_object_by_name(ptr::null_mut(), units)? }.unwrap_or(ptr::null_mut()))
    }

    /// The reflected property `name` declared by `owner` or one of its supers.
    ///
    /// # Safety
    /// `owner` is a live struct, class or function.
    unsafe fn property_in(&self, owner: *mut UStruct, name: &str) -> RuntimeResult<*mut UProperty> {
        let name_index = self.access.intern_str(name, FindName::Find)?;
        let property_class = self.access.native_class("Core.Property")?;
        let property =
            unsafe { self.access.find_field(owner, name_index, property_class) }.cast::<UProperty>();
        if property.is_null() {
            return Err(RuntimeError::new("AOT struct variable has no reflected property").with_context(name));
        }
        Ok(property)
    }

    /// The reflected property of a struct-typed variable declared by the class or struct at `owner`.
    ///
    /// # Safety
    /// Reads canonical object tables only.
    pub unsafe fn variable_property(&self, path: &str, name: &str) -> RuntimeResult<*mut UProperty> {
        let owner = unsafe { self.object_const(path)? };
        if owner.is_null() {
            return Err(RuntimeError::new("AOT struct variable owner is not loaded").with_context(path));
        }
        unsafe { self.property_in(owner.cast(), name) }
    }

    /// `Let` of a struct with managed members: the interpreter evaluated the source variable
    /// into the destination with the property's complete value copy. A null source (reached
    /// through `None`) zero-fills the destination after releasing its members.
    ///
    /// # Safety
    /// `destination` and `source` are null or live variables of `property`'s struct type.
    pub unsafe fn copy_struct(
        &self,
        property: *mut UProperty,
        destination: Lv,
        source: Lv,
    ) -> RuntimeResult<()> {
        if destination.addr.is_null() {
            return Ok(());
        }
        unsafe {
            if source.addr.is_null() {
                self.access.property_value(
                    Hp2ValueOperation::ValueDestroy,
                    property,
                    destination.addr.cast(),
                    ptr::null_mut(),
                    0,
                    None,
                )?;
                ptr::write_bytes(destination.addr, 0, (*property).element_size as usize);
                return Ok(());
            }
            self.access.property_value(
                Hp2ValueOperation::ValueCopyComplete,
                property,
                destination.addr.cast(),
                source.addr.cast(),
                0,
                None,
            )?;
        }
        Ok(())
    }

    /// `StructCmpEq`/`StructCmpNe`: the reflected identical-value comparison of two plain structs.
    ///
    /// # Safety
    /// `structure` is the live struct and both buffers hold exactly one value of it.
    pub unsafe fn struct_identical(
        &self,
        structure: *mut UObject,
        first: &mut [u8],
        second: &mut [u8],
    ) -> RuntimeResult<bool> {
        if structure.is_null() {
            return Err(RuntimeError::new("AOT struct comparison type is not loaded"));
        }
        let equal = unsafe {
            self.access.property_value(
                Hp2ValueOperation::ValueIdentical,
                structure.cast(),
                first.as_mut_ptr().cast(),
                second.as_mut_ptr().cast(),
                0,
                None,
            )?
        };
        Ok(equal as u32 != 0)
    }

    /// `New`'s default outer: the receiver, unless it is the unregistered object (index -1).
    ///
    /// # Safety
    /// `object` is live.
    pub unsafe fn new_outer(&self, object: *mut UObject) -> *mut UObject {
        if unsafe { (*object).index } != -1 { object } else { ptr::null_mut() }
    }

    /// `New`: forbidden flags warn (and are dropped), a null outer is the transient package,
    /// and a null class yields None without constructing.
    ///
    /// # Safety
    /// `outer` and `class` are null or live objects.
    pub unsafe fn new_object(
        &self,
        outer: *mut UObject,
        name: i32,
        flags: u32,
        class: *mut UObject,
    ) -> RuntimeResult<*mut UObject> {
        const ALLOWED: u32 = 0x0070_4005;
        let forbidden = flags & !ALLOWED;
        if forbidden != 0 {
            self.access.emit_warning(&wide(&format!("new: Flags {forbidden:08X} not allowed")))?;
        }
        let outer = if outer.is_null() { self.access.transient_package() } else { outer };
        if class.is_null() {
            return Ok(ptr::null_mut());
        }
        unsafe {
            self.access.construct_object(
                class.cast::<UClass>(),
                outer,
                name,
                flags & ALLOWED,
                ptr::null_mut(),
            )
        }
    }

    /// `DynamicCast` / `MetaCast`: the candidate when it matches, else null.
    ///
    /// # Safety
    /// `candidate` and `class` are null or live objects.
    pub unsafe fn cast(
        &self,
        candidate: *mut UObject,
        class: *mut UObject,
        meta: bool,
    ) -> RuntimeResult<*mut UObject> {
        let mut result = ptr::null_mut::<UObject>();
        unsafe {
            crate::vm_convert::cast_with(
                candidate.cast(),
                class.cast(),
                meta,
                (&raw mut result).cast(),
                |object| {
                    Ok::<_, RuntimeError>(crate::object_model::is_a(
                        object,
                        self.access.native_class("Class")?.cast(),
                    ))
                },
            )?;
        }
        Ok(result)
    }

    /// Resolves a virtual (`global == false`, state-first) or global (class-only) call target by
    /// name, before the arguments are evaluated.
    ///
    /// # Errors
    /// The interpreter's "function lookup failed" error when no such function exists.
    ///
    /// # Safety
    /// `object` is a live object.
    pub unsafe fn resolve_name(
        &self,
        object: *mut UObject,
        name: &str,
        global: bool,
    ) -> RuntimeResult<Callee> {
        let index = self.access.intern_str(name, FindName::Find)?;
        let function = unsafe { self.access.find_object_function_by_name(object, index, global)? };
        if function.is_null() {
            let mut message = wide("Core VM function lookup failed: ");
            message.extend(unsafe { self.access.object_path_text(object)? });
            message.extend(wide(" -> "));
            message.extend(wide(name));
            return Err(RuntimeError::from_utf32(message));
        }
        unsafe { self.callee(object, function) }
    }

    /// Resolves an exact (`FinalFunction`) call target by canonical function path.
    ///
    /// # Errors
    /// The interpreter's "function lookup failed" error when the object is not loaded.
    ///
    /// # Safety
    /// `object` is the receiver, used for the diagnostic and the redirect check.
    pub unsafe fn resolve_exact(&self, object: *mut UObject, path: &str) -> RuntimeResult<Callee> {
        let function = unsafe { self.object_const(path)? }.cast::<UFunction>();
        if function.is_null() {
            let mut message = wide("Core VM function lookup failed: ");
            message.extend(unsafe { self.access.object_path_text(object)? });
            message.extend(wide(" -> object "));
            message.extend(wide(path));
            return Err(RuntimeError::from_utf32(message));
        }
        unsafe { self.callee(object, function) }
    }

    /// Resolves an indexed native by its numeric slot to the declared function the catalog owns.
    ///
    /// # Errors
    /// Fails when no frame-free binding owns the index.
    pub fn resolve_native(&self, index: u16) -> RuntimeResult<Callee> {
        let spec = self
            .access
            .core_frame_free_native_by_index(index)
            .or_else(|| self.access.frame_free_native_by_index(index))
            .ok_or_else(|| {
                RuntimeError::new("Core VM native has no Rust binding").with_context(&index.to_string())
            })?;
        let function = self.access.declared_native_function(spec)?;
        let (signature, shape) = self.access.native_signature(function)?;
        Ok(Callee { function, signature, argument_count: shape.argument_count, spec: Some(spec) })
    }

    unsafe fn callee(&self, object: *mut UObject, function: *mut UFunction) -> RuntimeResult<Callee> {
        unsafe {
            crate::core_vm::redirect_script_function(self.access, object, function)?;
        }
        if crate::debug_trace::enabled() {
            crate::debug_trace::vm_call(self.access, object.cast(), function.cast());
        }
        let spec = if unsafe { (*function).function_flags } & FUNC_NATIVE != 0 {
            match unsafe { crate::object_owner::OwnedFunctionRecord::binding(function.cast())? } {
                Some(crate::object_owner::CanonicalNativeBinding::FrameFree(spec)) => Some(spec),
                None => {
                    return Err(unsafe {
                        crate::core_vm::missing_native_function_error(self.access, function)
                    });
                }
                _ => {
                    return Err(RuntimeError::new(
                        "Native functions require their frame-free native adapter",
                    ));
                }
            }
        } else {
            None
        };
        let (signature, shape) = self.access.native_signature(function)?;
        Ok(Callee { function, signature, argument_count: shape.argument_count, spec })
    }

    /// Calls `callee` on `object` with arguments written by `build`, then reads the return slot
    /// through `read` before the parameter block is torn down.
    ///
    /// `entry` is the bytecode offset at the call's opcode (the offset the interpreter's RNG
    /// trace scope reports) and `after` the offset after the argument terminator (the offset a
    /// native's diagnostics report). The parameter block is rooted while the arguments evaluate.
    ///
    /// The parameter prefix (`P` bytes) and return slot (`R` bytes) are stack-backed.
    /// Generated call sites bound both sizes over their frozen retail dispatch domain.
    ///
    /// # Safety
    /// `callee` was resolved for `object`; `build` writes exactly the declared arguments in order.
    pub unsafe fn invoke<T, const P: usize, const R: usize>(
        &self,
        callee: Callee,
        object: *mut UObject,
        entry: C::Position,
        after: C::Position,
        iteration: Option<IterationHost<'_>>,
        build: impl FnOnce(&mut Args<'a>) -> RuntimeResult<()>,
        read: impl FnOnce(*mut u8, &'static ScriptSignature) -> T,
    ) -> RuntimeResult<T> {
        let mut params = MaybeUninit::<Stack<P>>::uninit();
        let mut result = MaybeUninit::<Stack<R>>::uninit();
        let mut build = Some(build);
        let mut read = Some(read);
        let mut value = None;
        unsafe {
            self.invoke_with(
                callee,
                object,
                entry,
                after,
                iteration,
                (params.as_mut_ptr().cast(), P),
                (result.as_mut_ptr().cast(), R),
                false,
                false,
                &mut |args| build.take().expect("argument builder runs once")(args),
                &mut |address, signature| {
                    value = Some(read.take().expect("result reader runs once")(address, signature))
                },
                &mut false,
            )?;
        }
        Ok(value.expect("a successful call reads its result"))
    }

    /// Evaluates a call into an already constructed caller-owned lvalue.
    ///
    /// This borrows the destination; it does not publish this frame's return slot.
    ///
    /// # Safety
    /// `destination` is a live constructed property matching the callee's return ABI
    /// and writable for `extent` bytes. The remaining requirements are those of
    /// [`Frame::invoke`].
    #[expect(
        clippy::too_many_arguments,
        reason = "generated hp2-script-aot call sites pass these positional arguments"
    )]
    pub unsafe fn invoke_into<const P: usize, const R: usize>(
        &self,
        callee: Callee,
        object: *mut UObject,
        entry: C::Position,
        after: C::Position,
        iteration: Option<IterationHost<'_>>,
        destination: *mut u8,
        extent: usize,
        return_kind: &str,
        struct_identity: Option<&str>,
        build: impl FnOnce(&mut Args<'a>) -> RuntimeResult<()>,
    ) -> RuntimeResult<()> {
        let returned = callee
            .signature
            .fields
            .iter()
            .find(|field| field.property_flags & CPF_RETURN_PARM != 0)
            .ok_or_else(|| RuntimeError::new("AOT destination call has no return value"))?;
        if destination.is_null()
            || returned.kind != return_kind
            || struct_identity.is_some_and(|identity| returned.type_identity != Some(identity))
            || extent != returned.element_size * returned.array_dim
            || extent > R
        {
            return Err(RuntimeError::new("AOT destination call result ABI mismatch"));
        }
        let mut params = MaybeUninit::<Stack<P>>::uninit();
        let mut build = Some(build);
        unsafe {
            self.invoke_with(
                callee,
                object,
                entry,
                after,
                iteration,
                (params.as_mut_ptr().cast(), P),
                (destination, extent),
                true,
                true,
                &mut |args| build.take().expect("argument builder runs once")(args),
                &mut |_, _| {},
                &mut true,
            )
        }
    }

    /// Capacity-/callback-erased call owner: one copy per execution scope.
    ///
    /// # Safety
    /// `params` and `result` are writable 16-byte-aligned scratch of the stated capacities.
    #[allow(clippy::too_many_arguments)]
    unsafe fn invoke_with(
        &self,
        callee: Callee,
        object: *mut UObject,
        entry: C::Position,
        after: C::Position,
        iteration: Option<IterationHost<'_>>,
        params: (*mut u8, usize),
        result: (*mut u8, usize),
        forwarded: bool,
        initialized: bool,
        build: &mut dyn FnMut(&mut Args<'a>) -> RuntimeResult<()>,
        read: &mut dyn FnMut(*mut u8, &'static ScriptSignature),
        written: &mut bool,
    ) -> RuntimeResult<()> {
        let access = self.access;
        access.require_script_execution()?;
        let function = callee.function;
        let signature = callee.signature;
        // The VM snapshots this before argument callbacks can reenter.
        let native_opcode =
            if callee.spec.is_some() { u32::from(unsafe { (*function).i_native }) } else { 0 };
        let scope = match callee.spec {
            Some(spec) => {
                let caller = self.context.caller(self.object, entry)?;
                crate::core_frame_free_natives::begin_scope_at(
                    access,
                    spec,
                    object,
                    caller.node.cast(),
                    caller.offset,
                )
                .map_err(|error| self.native_call_error(callee, native_opcode, error))?
            }
            None => crate::core_frame_free_natives::TraceScope::none(),
        };
        let size = usize::from(signature.parms_size);
        let align = if signature.properties_align.is_power_of_two() { signature.properties_align } else { 1 };
        // A return value is delivered through separate storage, as every interpreter call does.
        let return_extent = signature
            .fields
            .iter()
            .find(|field| field.property_flags & CPF_RETURN_PARM != 0)
            .map(|field| field.element_size * field.array_dim);
        let result_size = return_extent.unwrap_or(0);
        if size > params.1 || result_size > result.1 || align > 16 {
            return Err(self.native_call_error(
                callee,
                native_opcode,
                RuntimeError::new("AOT call target exceeds generated ABI storage bounds"),
            ));
        }
        let params_address = params.0;
        let result_address = result.0;
        // A scratch return starts empty; a forwarded return already belongs to the caller.
        if !forwarded {
            unsafe {
                ptr::write_bytes(result_address, 0, result_size);
            }
        }
        if let Err(error) = unsafe { crate::core_vm::construct_function_parameters(function, params_address) }
        {
            return Err(self.native_call_error(
                callee,
                native_opcode,
                error.with_context("constructing call parameters"),
            ));
        }
        let string_return = signature
            .fields
            .iter()
            .any(|field| field.property_flags & CPF_RETURN_PARM != 0 && field.kind == "Core.StrProperty");
        let result_pointer = if return_extent.is_some() { result_address } else { ptr::null_mut() };
        let result_storage = return_extent.map(|len| CallStorage { address: result_address, len });
        let reference_mask = callee.spec.map_or(0, |spec| access.frame_free_reference_mask(spec));
        let mut native_error_wrapped = false;
        let outcome = unsafe {
            access.with_script_argument_roots(object, function, params_address, result_pointer.cast(), || {
                let outcome = (|| -> RuntimeResult<()> {
                    let mut args = Args {
                        access,
                        object,
                        callee,
                        params: params_address,
                        presence: [false; MAX_ARGUMENTS],
                        count: 0,
                        outs: [OutDestination {
                            argument: 0,
                            storage: CallStorage { address: ptr::null_mut(), len: 0 },
                            bit_mask: 0,
                        }; MAX_ARGUMENTS],
                        out_count: 0,
                        reference_mask,
                        fields: signature.fields,
                    };
                    build(&mut args)?;
                    if args.count != callee.argument_count {
                        return Err(RuntimeError::new("AOT call argument count does not match the callee"));
                    }
                    let caller = self.context.caller(self.object, after)?;
                    let (shape_signature, shape) = access.native_signature(function)?;
                    debug_assert!(ptr::eq(shape_signature, signature));
                    let storage =
                        CallStorage { address: params_address, len: usize::from(signature.parms_size) };
                    let presence = &args.presence[..args.count];
                    let outs = &args.outs[..args.out_count];
                    let mut native = NativeCall::from_validated(
                        signature,
                        shape,
                        storage,
                        result_storage,
                        presence,
                        outs,
                        initialized,
                        if callee.spec.is_some() { reference_mask } else { 0 },
                    )?;
                    if callee.spec.is_some() {
                        native.set_caller(caller);
                        if scope.is_open() {
                            native.set_trace_scope_open();
                        }
                    }
                    if let Some(host) = iteration {
                        native.set_iteration(host);
                    }
                    let execution = access.execute_script_function(object, function, &mut native);
                    // The common native owner decorates execution/default failures.
                    // Preparation and teardown still belong to this call's boundary.
                    native_error_wrapped = callee.spec.is_some() && execution.is_err();
                    *written = native.return_is_initialized();
                    execution?;
                    read(result_pointer, signature);
                    Ok(())
                })();
                let teardown =
                    crate::core_vm::destroy_function_values(access, function, params_address, true);
                let result_teardown = if string_return && !forwarded {
                    crate::core_vm::release_string(access, result_address.cast())
                } else {
                    Ok(())
                };
                match (outcome, teardown, result_teardown) {
                    (Err(error), _, _) | (Ok(()), Err(error), _) | (Ok(()), Ok(()), Err(error)) => Err(error),
                    (Ok(()), Ok(()), Ok(())) => Ok(()),
                }
            })
        };
        drop(scope);
        if native_error_wrapped {
            outcome
        } else {
            outcome.map_err(|error| self.native_call_error(callee, native_opcode, error))
        }
    }

    /// Reads a name's text for `NameToString`.
    ///
    /// # Errors
    /// Fails for a name outside the table.
    pub fn name_text(&self, index: i32) -> RuntimeResult<Vec<u32>> {
        self.access.name_text(index).map(computed)
    }

    /// The object path text for `ObjectToString`.
    ///
    /// # Safety
    /// `object` is null or live.
    pub unsafe fn object_path(&self, object: *mut UObject) -> RuntimeResult<Vec<u32>> {
        unsafe { self.access.object_path_text(object) }.map(computed)
    }

    /// `StringToInt` (and the byte form's int parse).
    ///
    /// # Errors
    /// Fails when the conversion services are unavailable or the parse reports failure.
    ///
    /// # Safety
    /// `text` needs no pointer guarantees (it is copied into a NUL-terminated buffer). Call only on
    /// the engine thread: parsing reads, and may lazily initialize, the process-wide ANSI
    /// conversion services, which are unsynchronized statics.
    pub unsafe fn str_to_int(&self, text: &[u32]) -> RuntimeResult<i32> {
        let text = tchars(text);
        unsafe { crate::vm_convert::parse_string_to_int(text.as_ptr(), ansi_services()?) }.map_err(|status| {
            RuntimeError::new("Core string-to-int conversion failed").with_context(&status.to_string())
        })
    }
    /// `StringToFloat`.
    ///
    /// # Errors
    /// As [`Frame::str_to_int`].
    ///
    /// # Safety
    /// `text` needs no pointer guarantees (it is copied into a NUL-terminated buffer). Call only on
    /// the engine thread: parsing reads, and may lazily initialize, the process-wide ANSI
    /// conversion services, which are unsynchronized statics.
    pub unsafe fn str_to_float(&self, text: &[u32]) -> RuntimeResult<f32> {
        let text = tchars(text);
        unsafe { crate::vm_convert::parse_string_to_float(text.as_ptr(), ansi_services()?) }.map_err(
            |status| {
                RuntimeError::new("Core string-to-float conversion failed").with_context(&status.to_string())
            },
        )
    }
    /// `StringToBool`.
    ///
    /// # Errors
    /// As [`Frame::str_to_int`].
    ///
    /// # Safety
    /// `text` needs no pointer guarantees (it is copied into a NUL-terminated buffer). Call only on
    /// the engine thread: parsing reads, and may lazily initialize, the process-wide ANSI
    /// conversion services, which are unsynchronized statics.
    pub unsafe fn str_to_bool(&self, text: &[u32]) -> RuntimeResult<bool> {
        let text = tchars(text);
        unsafe { crate::vm_convert::parse_string_to_bool(text.as_ptr(), ansi_services()?) }
            .map(|value| value != 0)
            .map_err(|status| {
                RuntimeError::new("Core string-to-bool conversion failed").with_context(&status.to_string())
            })
    }
    /// `StringToVector`.
    ///
    /// # Errors
    /// As [`Frame::str_to_int`].
    ///
    /// # Safety
    /// `text` needs no pointer guarantees (it is copied into a NUL-terminated buffer). Call only on
    /// the engine thread: parsing reads, and may lazily initialize, the process-wide ANSI
    /// conversion services, which are unsynchronized statics.
    pub unsafe fn str_to_vector(&self, text: &[u32]) -> RuntimeResult<FVector> {
        let text = tchars(text);
        unsafe { crate::vm_convert::parse_string_to_vector(text.as_ptr(), ansi_services()?) }.map_err(
            |status| {
                RuntimeError::new("Core string-to-vector conversion failed").with_context(&status.to_string())
            },
        )
    }
    /// `StringToRotator`.
    ///
    /// # Errors
    /// As [`Frame::str_to_int`].
    ///
    /// # Safety
    /// `text` needs no pointer guarantees (it is copied into a NUL-terminated buffer). Call only on
    /// the engine thread: parsing reads, and may lazily initialize, the process-wide ANSI
    /// conversion services, which are unsynchronized statics.
    pub unsafe fn str_to_rotator(&self, text: &[u32]) -> RuntimeResult<FRotator> {
        let text = tchars(text);
        unsafe { crate::vm_convert::parse_string_to_rotator(text.as_ptr(), ansi_services()?) }.map_err(
            |status| {
                RuntimeError::new("Core string-to-rotator conversion failed")
                    .with_context(&status.to_string())
            },
        )
    }
    /// `StringToName`: an existing name, else the none name.
    ///
    /// # Errors
    /// Propagates the name table's failure.
    pub fn str_to_name(&self, text: &[u32]) -> RuntimeResult<i32> {
        self.access.find_name(text_of(text))
    }
    /// `NameToBool`: whether the name is not `None`.
    ///
    /// # Errors
    /// Fails when `None` cannot be interned.
    pub fn name_to_bool(&self, value: i32) -> RuntimeResult<bool> {
        let none = self.access.intern_str("None", FindName::Find)?;
        Ok(crate::vm_convert::name_to_bool(value, none) != 0)
    }
    /// `ByteToString`.
    #[must_use]
    pub fn byte_to_str(&self, value: u8) -> Vec<u32> {
        computed(crate::core_vm::formatted_vm_number(|buffer| {
            crate::ansi::format_int(i32::from(value), buffer)
        }))
    }
    /// `IntToString`.
    #[must_use]
    pub fn int_to_str(&self, value: i32) -> Vec<u32> {
        computed(crate::core_vm::formatted_vm_number(|buffer| crate::ansi::format_int(value, buffer)))
    }
    /// `FloatToString`.
    #[must_use]
    pub fn float_to_str(&self, value: f32) -> Vec<u32> {
        computed(crate::core_vm::formatted_vm_number(|buffer| crate::ansi::format_float(value, buffer)))
    }
    /// `BoolToString`: the localized truth text.
    #[must_use]
    pub fn bool_to_str(&self, value: bool) -> Vec<u32> {
        // SAFETY: the localized truth strings are fixed 64-unit NUL-terminated tables.
        unsafe {
            let source = if value {
                (&raw const crate::vm_convert::G_TRUE).cast::<crate::ansi::Tchar>()
            } else {
                (&raw const crate::vm_convert::G_FALSE).cast::<crate::ansi::Tchar>()
            };
            computed(
                (0..64)
                    .map(|offset| source.add(offset).read() as u32)
                    .take_while(|&unit| unit != 0)
                    .collect(),
            )
        }
    }
    /// `VectorToString`.
    #[must_use]
    pub fn vector_to_str(&self, value: FVector) -> Vec<u32> {
        computed(crate::core_vm::formatted_vm_vector(value))
    }
    /// `RotatorToString`.
    #[must_use]
    pub fn rotator_to_str(&self, value: FRotator) -> Vec<u32> {
        computed(crate::core_vm::formatted_vm_rotator(value))
    }
    /// `VectorToRotator`.
    #[must_use]
    pub fn vector_to_rotator(&self, value: FVector) -> FRotator {
        crate::math::vector_rotation(value)
    }
    /// `RotatorToVector`.
    #[must_use]
    pub fn rotator_to_vector(&self, value: FRotator) -> FVector {
        crate::math::rotator_vector(value, crate::math::trig_table())
    }
}

impl<'a, 'c> Frame<'a, FunctionScope<'a, 'c>> {
    /// Opens the executing frame over the call owner's local storage.
    ///
    /// # Safety
    /// `call` is the compiled entry's view: `parameter_storage().address` is the base of the
    /// function's complete parameter/local/return storage.
    #[inline]
    pub unsafe fn enter(
        access: CoreAccess<'a>,
        object: *mut UObject,
        function: *mut UFunction,
        call: &'a mut NativeCall<'c>,
    ) -> Self {
        let base = call.parameter_storage().address;
        let slots = access.script_runtime().published_lvalues();
        assert!(!slots.is_null(), "compiled frame entered outside the common compiled call owner");
        // SAFETY: the owner published the chain's slots for the duration of this entry call,
        // which encloses this frame.
        Frame { access, object, context: FunctionScope { function, base, call }, slots: unsafe { &*slots } }
    }
    /// The interpreter's per-statement runaway-loop guard (one count per root statement step).
    ///
    /// # Errors
    /// Fails only when the diagnostic category itself fails.
    #[inline]
    pub fn step(&self) -> RuntimeResult<()> {
        crate::core_vm::check_runaway(self.access, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), 0)
            .map_err(|error| error.with_context("checking Core VM runaway guard"))
    }
    /// A local or parameter by layout offset.
    #[inline]
    #[must_use]
    pub fn local(&self, offset: usize) -> *mut u8 {
        // SAFETY: the binding descriptor validated every offset against the loaded layout.
        unsafe { self.context.base.add(offset) }
    }
    /// The reflected property of a struct-typed local or parameter of the executing function.
    ///
    /// # Safety
    /// The frame's function is live.
    pub unsafe fn local_property(&self, name: &str) -> RuntimeResult<*mut UProperty> {
        unsafe { self.property_in(self.context.function.cast(), name) }
    }
    /// Writes a bool return (a whole 0/1 word when the result is separate storage).
    ///
    /// # Errors
    /// Fails when the signature has no matching return.
    pub fn ret_bool(&mut self, value: bool) -> RuntimeResult<()> {
        self.context.call.set_boolean(CallValue::Return, 0, value)
    }
    /// Writes a byte return.
    ///
    /// # Errors
    /// As [`Frame::ret_bool`].
    pub fn ret_byte(&mut self, value: u8) -> RuntimeResult<()> {
        self.context.call.set_byte(CallValue::Return, 0, value)
    }
    /// Writes an int return.
    ///
    /// # Errors
    /// As [`Frame::ret_bool`].
    pub fn ret_int(&mut self, value: i32) -> RuntimeResult<()> {
        self.context.call.set_int(CallValue::Return, 0, value)
    }
    /// Writes a float return.
    ///
    /// # Errors
    /// As [`Frame::ret_bool`].
    pub fn ret_float(&mut self, value: f32) -> RuntimeResult<()> {
        self.context.call.set_float(CallValue::Return, 0, value)
    }
    /// Writes a name return.
    ///
    /// # Safety
    /// `value` is a live name index.
    pub unsafe fn ret_name(&mut self, value: i32) -> RuntimeResult<()> {
        unsafe { self.context.call.set_name(CallValue::Return, 0, value.to_ne_bytes()) }
    }
    /// Writes an object return.
    ///
    /// # Safety
    /// `value` is null or a live property-compatible object.
    pub unsafe fn ret_object(&mut self, value: *mut UObject) -> RuntimeResult<()> {
        unsafe { self.context.call.set_object(CallValue::Return, 0, value) }
    }
    /// Writes a string return from its exact raw image.
    ///
    /// # Errors
    /// As [`Frame::ret_bool`].
    pub fn ret_string(&mut self, image: &[u32]) -> RuntimeResult<()> {
        self.context.call.set_string_image(CallValue::Return, 0, image)
    }
    /// Writes a vector return.
    ///
    /// # Errors
    /// As [`Frame::ret_bool`].
    pub fn ret_vector(&mut self, value: FVector) -> RuntimeResult<()> {
        self.context.call.set_vector(CallValue::Return, 0, value)
    }
    /// Writes a rotator return.
    ///
    /// # Errors
    /// As [`Frame::ret_bool`].
    pub fn ret_rotator(&mut self, value: FRotator) -> RuntimeResult<()> {
        let slot = self.context.call.value_address(CallValue::Return, 0)?;
        if !slot_matches(Slot::Rotator, slot.field) || slot.extent != std::mem::size_of::<FRotator>() {
            return Err(RuntimeError::new("native call value is not a Rotator"));
        }
        // SAFETY: Rotator has no managed members; the checked slot is writable.
        unsafe {
            wr(slot.address, value);
        }
        // SAFETY: the complete value was just written.
        unsafe {
            self.context.call.mark_return_initialized();
        }
        Ok(())
    }
    /// Writes a plain-data struct return from its raw bytes.
    ///
    /// # Errors
    /// As [`Frame::ret_bool`].
    pub fn ret_pod(&mut self, bytes: &[u8]) -> RuntimeResult<()> {
        let slot = self.context.call.value_address(CallValue::Return, 0)?;
        if !slot_matches(Slot::Pod, slot.field) || slot.extent != bytes.len() {
            return Err(RuntimeError::new("native call value is not the expected struct"));
        }
        // SAFETY: plain data; the checked slot is writable for `extent` bytes.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), slot.address, bytes.len());
        }
        // SAFETY: the complete value was just written.
        unsafe {
            self.context.call.mark_return_initialized();
        }
        Ok(())
    }
    /// Evaluates a returned call directly into this frame's return destination.
    ///
    /// # Safety
    /// The callee's return ABI matches this function's return, and the remaining
    /// requirements are those of [`Frame::invoke`].
    pub unsafe fn invoke_return<const P: usize, const R: usize>(
        &self,
        callee: Callee,
        object: *mut UObject,
        entry: u32,
        after: u32,
        iteration: Option<IterationHost<'_>>,
        build: impl FnOnce(&mut Args<'a>) -> RuntimeResult<()>,
    ) -> RuntimeResult<()> {
        let slot = self.context.call.value_address(CallValue::Return, 0)?;
        let returned = callee
            .signature
            .fields
            .iter()
            .find(|field| field.property_flags & CPF_RETURN_PARM != 0)
            .ok_or_else(|| RuntimeError::new("AOT returned call has no return value"))?;
        if slot.field.kind != returned.kind
            || slot.extent != returned.element_size * returned.array_dim
            || slot.extent > R
        {
            return Err(RuntimeError::new("AOT returned call result ABI mismatch"));
        }
        let initialized = self.context.call.return_is_initialized();
        let mut params = MaybeUninit::<Stack<P>>::uninit();
        let mut scratch = MaybeUninit::<Stack<R>>::uninit();
        let destination = if initialized { slot.address } else { scratch.as_mut_ptr().cast::<u8>() };
        if !initialized {
            // Scratch is constructed, but remains unpublished until the callee writes.
            unsafe {
                ptr::write_bytes(destination, 0, slot.extent);
            }
        }
        let mut build = Some(build);
        let mut written = initialized;
        let outcome = unsafe {
            self.invoke_with(
                callee,
                object,
                entry,
                after,
                iteration,
                (params.as_mut_ptr().cast(), P),
                (destination, R),
                true,
                initialized,
                &mut |args| build.take().expect("argument builder runs once")(args),
                &mut |_, _| {},
                &mut written,
            )
        };
        if !initialized && written {
            // Move the complete property, including managed ownership, out of scratch.
            unsafe {
                ptr::copy_nonoverlapping(destination, slot.address, slot.extent);
                self.context.call.mark_return_initialized();
            }
        }
        outcome
    }
    /// Clears the return bytes for a null Context with a nonzero clear operand.
    ///
    /// # Safety
    /// The context expression's result has the same extent as this return slot.
    pub unsafe fn clear_return(&self) -> RuntimeResult<()> {
        let slot = self.context.call.value_address(CallValue::Return, 0)?;
        // SAFETY: this is the interpreter's raw Context clear, not property assignment.
        unsafe {
            ptr::write_bytes(slot.address, 0, slot.extent);
            self.context.call.mark_return_initialized();
        }
        Ok(())
    }
}

impl<'a> Frame<'a, StateScope<'a>> {
    /// Opens a statement over the real state owner, without local/parameter storage.
    ///
    /// # Safety
    /// Called inside this context's native body, with its live receiver and validated layout.
    pub unsafe fn enter_state(
        access: CoreAccess<'a>,
        object: *mut UObject,
        context: &'a crate::script_state_runtime::StateContext,
    ) -> Self {
        let slots = access.script_runtime().published_lvalues();
        assert!(!slots.is_null(), "state expression entered outside the native state owner");
        // SAFETY: the statement owner publishes these slots until this body returns.
        Self { access, object, context: StateScope { context }, slots: unsafe { &*slots } }
    }
}

/// Evaluates the `Switch` string comparison: case-insensitive equality of the texts.
///
/// # Safety
/// Both slices are exact FString images.
#[must_use]
pub unsafe fn string_case_equal(a: &[u32], b: &[u32]) -> bool {
    let a = tchars(a);
    let b = tchars(b);
    unsafe { crate::ansi::stricmp(a.as_ptr(), b.as_ptr()) == 0 }
}

#[cfg(test)]
mod tests {
    use super::{computed, cv, rd_str, switch_eq, wr_str};
    use hp2_abi::engine::generated::TArrayRaw;

    fn empty() -> TArrayRaw {
        TArrayRaw { data: std::ptr::null_mut(), num: 0, max: 0 }
    }

    /// The interpreter's `StringConst` kernel: what an interpreted constant leaves in its target.
    fn vm_constant(text: &str) -> TArrayRaw {
        let mut code = text.bytes().chain([0]).collect::<Vec<u8>>();
        let mut cursor = code.as_mut_ptr();
        let mut value = empty();
        // SAFETY: `cursor` walks a NUL-terminated ANSI literal; `value` is a fresh FString header.
        unsafe {
            crate::vm_flow::execute_string_constant(
                false,
                &raw mut cursor,
                &raw mut value,
                crate::array_storage::system_allocator(),
            )
        }
        .unwrap();
        value
    }

    /// The interpreter's computed-string writer (casts, name/object text, native results).
    fn vm_computed(text: &str) -> TArrayRaw {
        let mut value = empty();
        let units = text.chars().map(u32::from).collect::<Vec<_>>();
        crate::core_vm::write_string(&raw mut value, &units).unwrap();
        value
    }

    fn raw_units(value: &TArrayRaw) -> Vec<u32> {
        if value.num <= 0 {
            return Vec::new();
        }
        // SAFETY: `num` units are live behind a non-empty header.
        unsafe { std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize) }.to_vec()
    }

    fn free(mut value: TArrayRaw) {
        // SAFETY: allocated by the system allocator by the helpers above.
        unsafe {
            crate::array_storage::release(
                crate::vm_string::slots(&raw mut value),
                crate::array_storage::system_allocator(),
            )
        }
        .unwrap();
    }

    fn assert_same(vm: TArrayRaw, image: &[u32]) {
        let mut mine = empty();
        // SAFETY: `mine` is a fresh FString header; the image is a separate snapshot.
        unsafe { wr_str((&raw mut mine).cast(), image) }.unwrap();
        assert_eq!(
            (mine.num, raw_units(&mine)),
            (vm.num, raw_units(&vm)),
            "exact FString element count and units"
        );
        // Reading back yields the same exact image.
        assert_eq!(unsafe { rd_str((&raw const mine).cast()) }, image);
        free(mine);
        free(vm);
    }

    fn text(value: &str) -> Vec<u32> {
        value.chars().map(u32::from).collect()
    }

    #[test]
    fn constant_empty_string_is_zero_element() {
        // A constant "" is num 0; the image carries no elements.
        let vm = vm_constant("");
        assert_eq!(vm.num, 0);
        assert_same(vm, &[]);
    }

    #[test]
    fn constant_text_string_includes_its_nul() {
        let vm = vm_constant("ab");
        assert_eq!(vm.num, 3);
        assert_same(vm, &[u32::from(b'a'), u32::from(b'b'), 0]);
    }

    #[test]
    fn computed_empty_string_has_one_element() {
        // write_string always counts the terminator: a computed "" is num 1, unlike the constant.
        let vm = vm_computed("");
        assert_eq!(vm.num, 1);
        assert_same(vm, &computed(Vec::new()));
        assert_eq!(computed(Vec::new()), [0]);
        assert_same(vm_computed("ab"), &computed(text("ab")));
        // Embedded NULs truncate, as the interpreter's writer does.
        assert_same(vm_computed("ab"), &computed(vec![u32::from(b'a'), u32::from(b'b'), 0, u32::from(b'c')]));
    }

    #[test]
    fn copy_of_stored_strings_preserves_the_source_count() {
        // A copy through the interpreter's FString assignment keeps the source's num.
        for (source, expected) in [(vm_constant(""), 0), (vm_computed(""), 1), (vm_constant("xy"), 3)] {
            let mut destination = vm_constant("old value");
            let mut source = source;
            let image = unsafe { rd_str((&raw const source).cast()) };
            // SAFETY: both are constructed FStrings with separate storage.
            unsafe {
                crate::string_storage::assign_with_allocator(
                    crate::vm_string::slots(&raw mut destination),
                    Some(crate::vm_string::slots(&raw mut source)),
                    std::ptr::null(),
                    false,
                    crate::array_storage::system_allocator(),
                    std::ptr::null(),
                )
            }
            .unwrap();
            assert_eq!(destination.num, expected);
            // The compiled image path overwrites a populated target identically.
            let mut mine = vm_constant("old value");
            unsafe { wr_str((&raw mut mine).cast(), &image) }.unwrap();
            assert_eq!((mine.num, raw_units(&mine)), (destination.num, raw_units(&destination)));
            free(mine);
            free(destination);
            free(source);
        }
    }

    #[test]
    fn string_switch_compares_text_case_insensitively() {
        // SAFETY: both operands are exact images.
        unsafe {
            // A constant "" (no elements) and a computed "" (lone NUL) compare equal.
            assert!(super::string_case_equal(&[], &computed(Vec::new())));
            assert!(super::string_case_equal(&computed(text("Ab")), &computed(text("aB"))));
            assert!(!super::string_case_equal(&computed(text("Ab")), &computed(text("Abc"))));
            assert!(!super::string_case_equal(&[], &computed(text("a"))));
        }
    }

    #[test]
    fn switch_compare_zero_extends_to_the_selector_width() {
        // An int selector against a byte case compares four bytes, the byte zero-extended.
        assert!(switch_eq(&7_i32.to_le_bytes(), &[7], 4));
        assert!(!switch_eq(&0x107_i32.to_le_bytes(), &[7], 4));
        // Only the first `width` bytes participate.
        assert!(switch_eq(&[1, 2, 3, 4], &[1, 2, 9, 9], 2));
        assert!(switch_eq(&[], &[], 4));
    }

    #[test]
    fn conversions_share_the_interpreter_kernels() {
        assert_eq!(cv::int_to_byte(0x1_05), crate::vm_convert::int_to_byte(0x1_05));
        assert_eq!(cv::float_to_int(-1.9), crate::vm_convert::float_to_int(-1.9));
        assert!(cv::byte_to_bool(2));
        assert!(!cv::byte_to_bool(0));
    }
}
