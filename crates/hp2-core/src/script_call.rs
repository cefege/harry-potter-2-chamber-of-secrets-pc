//! Borrowed, frame-free storage for compiled script calls.
//!
//! This view neither constructs nor destroys property values. The call owner keeps
//! their storage alive, roots it, and performs ordered out-parameter copyback.

use crate::core_access::{RuntimeError, RuntimeResult};
use crate::script_binding::{ScriptFieldDescriptor, ScriptSignature};
use hp2_abi::engine::generated::{UObject, UStruct};
use std::cell::Cell;
use std::marker::PhantomData;
use std::mem::size_of;

const CPF_PARM: u64 = 0x80;
const CPF_OUT_PARM: u64 = 0x100;
const CPF_RETURN_PARM: u64 = 0x400;

/// The admission path; nested calls are not event calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CallOrigin {
    ProcessEvent,
    Script,
}

/// A writable storage region supplied and owned by the caller.
#[derive(Clone, Copy, Debug)]
pub struct CallStorage {
    pub address: *mut u8,
    pub len: usize,
}

/// A destination for one out argument, in caller argument order.
///
/// `argument` is the zero-based ordinal among non-return parameters. For a
/// packed bool, `bit_mask` is the destination's mask, which can differ from
/// the parameter's mask. Other kinds require a zero mask.
#[derive(Clone, Copy, Debug)]
pub struct OutDestination {
    pub argument: usize,
    pub storage: CallStorage,
    pub bit_mask: u32,
}

/// Selects a non-return argument, effective return, or declared local field index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CallValue {
    Argument(usize),
    Return,
    Local(usize),
}

/// A checked raw property element, not a Rust reference to its contents.
#[derive(Clone, Copy, Debug)]
pub struct ValueAddress<'a> {
    pub field: &'a ScriptFieldDescriptor,
    pub address: *mut u8,
    pub extent: usize,
}

/// The executing script node that issued a native call, for diagnostics and caller-bit queries.
///
/// The node is a live function, state, or class record, not necessarily a `UFunction`.
/// Interpreted callers record the offset after consuming the call's arguments. Compiled
/// callers supply the corresponding original offset (or 0 when there is no source position).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeCaller {
    /// Object executing the caller's script.
    pub object: *mut UObject,
    /// The caller's actual code owner, with its common `UStruct` prefix.
    pub node: *mut UStruct,
    /// Code offset relative to the node's script start, as printed in script warnings.
    pub offset: u32,
}

/// A call's borrowed parameter storage, effective return and copyback targets.
///
/// Argument ordinals follow descriptor order after filtering out locals and
/// the return property. The presence slice has exactly one entry per such
/// argument, independent of the contents of its initialized parameter slot.
/// Runs a foreach body: the host calls `next` for each step, stopping when it returns `Ok(false)`.
/// Only an interpreted `foreach` caller supplies one; the host owns the bytecode loop.
pub type IterationHost<'call> = &'call dyn Fn(&mut dyn FnMut() -> RuntimeResult<bool>) -> RuntimeResult<()>;

pub struct NativeCall<'call> {
    references: u64,
    iteration: Option<IterationHost<'call>>,
    outputs_live: Cell<bool>,
    caller: Option<NativeCaller>,
    trace_scope_open: bool,
    signature: &'call ScriptSignature,
    parameters: CallStorage,
    result: Option<CallStorage>,
    result_initialized: Cell<bool>,
    result_sink: Option<&'call Cell<bool>>,
    locals: Option<CallStorage>,
    presence: &'call [bool],
    defaults_resolved: Cell<u64>,
    out_destinations: &'call [OutDestination],
    _storage: PhantomData<&'call mut [u8]>,
    shape: CallShape,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CallShape {
    pub argument_count: usize,
    pub return_field: Option<&'static ScriptFieldDescriptor>,
    contiguous_arguments: bool,
}

pub(crate) fn validate_signature(signature: &ScriptSignature) -> RuntimeResult<CallShape> {
    if usize::from(signature.parms_size) > signature.properties_size
        || !(signature.properties_align.is_power_of_two()
            || (signature.properties_size == 0 && signature.properties_align == 0))
        || signature.properties_align > 16
    {
        return Err(RuntimeError::new("native call local storage layout is invalid"));
    }
    let mut parm_count = 0usize;
    let mut shape = CallShape { argument_count: 0, return_field: None, contiguous_arguments: true };
    for (index, field) in signature.fields.iter().enumerate() {
        if field.element_size == 0 || field.array_dim == 0 {
            return Err(RuntimeError::new("native call field has zero extent"));
        }
        let end = field
            .element_size
            .checked_mul(field.array_dim)
            .and_then(|size| field.offset.checked_add(size))
            .ok_or_else(|| RuntimeError::new("native call field extent overflows"))?;
        if end > signature.properties_size {
            return Err(RuntimeError::new("native call field exceeds local storage"));
        }
        if field.kind == "Core.BoolProperty" {
            if field.element_size != 4 || !field.bit_mask.is_power_of_two() {
                return Err(RuntimeError::new("native call boolean layout is invalid"));
            }
        } else if field.bit_mask != 0 {
            return Err(RuntimeError::new("native call non-boolean field has a mask"));
        }
        let is_parm = field.property_flags & CPF_PARM != 0;
        let is_return = field.property_flags & CPF_RETURN_PARM != 0;
        if is_return && !is_parm {
            return Err(RuntimeError::new("native call return is not a parameter"));
        }
        if is_parm {
            if end > usize::from(signature.parms_size) {
                return Err(RuntimeError::new("native call parameter exceeds parameter storage"));
            }
            parm_count += 1;
            if is_return {
                if shape.return_field.replace(field).is_some() {
                    return Err(RuntimeError::new("native call has multiple return properties"));
                }
            } else {
                shape.contiguous_arguments &= index == shape.argument_count;
                shape.argument_count += 1;
            }
        }
    }
    if parm_count != usize::from(signature.num_parms) {
        return Err(RuntimeError::new("native call parameter count mismatch"));
    }
    match shape.return_field {
        Some(field)
            if signature.return_value_offset != u16::MAX
                && field.offset == usize::from(signature.return_value_offset) => {}
        None if signature.return_value_offset == u16::MAX => {}
        _ => return Err(RuntimeError::new("native call return offset mismatch")),
    }
    Ok(shape)
}

impl<'call> NativeCall<'call> {
    /// Validates the reflected signature and the caller-provided storage shape.
    ///
    /// `result` overrides the reflected return slot. Without an override the
    /// return property occupies its normal offset in `parameters`. Void calls
    /// must not supply a result region. Out destinations are never synthesized.
    ///
    /// # Safety
    /// Each nonempty storage region must remain allocated and readable/writable
    /// for the entire call, including reentrant callbacks, with initialized values
    /// of the reflected property types. The owner must uphold the property value
    /// and GC lifetimes and ensure accesses are synchronized with reentrant code.
    /// Destinations must describe valid property-compatible lvalues; their memory
    /// may alias one another, the parameters, or the result. No Rust references
    /// to these regions may conflict with access through this view. The signature
    /// must be the validated signature for the actual loaded function.
    pub unsafe fn new(
        signature: &'call ScriptSignature,
        parameters: CallStorage,
        result: Option<CallStorage>,
        presence: &'call [bool],
        out_destinations: &'call [OutDestination],
    ) -> RuntimeResult<Self> {
        let shape = validate_signature(signature)?;
        // SAFETY: validation above establishes the signature; storage retains
        // the caller's explicit lifetime, type and reentry requirements.
        unsafe {
            Self::from_validated(signature, shape, parameters, result, presence, out_destinations, true, 0)
        }
    }

    /// Creates a call with a separate output-only result that has no prior value.
    ///
    /// # Safety
    /// As [`NativeCall::new`], except that `result` need not be initialized.
    /// The selected callee and any raw result writers must not read an unconstructed
    /// return and must publish any complete write. A callee may return without writing;
    /// in that case the result remains output-only. In particular, callers must not use
    /// this for an interpreted managed return whose expression assigns into an
    /// already-constructed value. Read or destroy the result only after
    /// [`NativeCall::return_is_initialized`] reports completion.
    pub unsafe fn new_output(
        signature: &'call ScriptSignature,
        parameters: CallStorage,
        result: CallStorage,
        presence: &'call [bool],
        out_destinations: &'call [OutDestination],
    ) -> RuntimeResult<Self> {
        let shape = validate_signature(signature)?;
        unsafe {
            Self::from_validated(
                signature,
                shape,
                parameters,
                Some(result),
                presence,
                out_destinations,
                false,
                0,
            )
        }
    }

    /// `new` for a native that takes some arguments by caller reference (see
    /// `FrameFreeReference`): each destination may target a declared out argument or an
    /// ordinal in `references`.
    ///
    /// # Safety
    /// As `new`.
    pub unsafe fn new_with_references(
        signature: &'call ScriptSignature,
        parameters: CallStorage,
        result: Option<CallStorage>,
        presence: &'call [bool],
        out_destinations: &'call [OutDestination],
        references: u64,
    ) -> RuntimeResult<Self> {
        let shape = validate_signature(signature)?;
        // SAFETY: as `new`.
        unsafe {
            Self::from_validated(
                signature,
                shape,
                parameters,
                result,
                presence,
                out_destinations,
                true,
                references,
            )
        }
    }

    /// Argument ordinals this call may write back through a caller lvalue besides declared outs.
    pub fn reference_arguments(&self) -> u64 {
        self.references
    }

    /// Reuses a cold-validated signature while checking this call's destinations.
    ///
    /// # Safety
    /// `shape` belongs to `signature`; all storage obeys `new`'s ownership contract.
    /// With `result_initialized == false`, a separate result is output-only:
    /// getters reject it until a complete write. Raw writers must publish completion.
    pub(crate) unsafe fn from_validated(
        signature: &'call ScriptSignature,
        shape: CallShape,
        parameters: CallStorage,
        result: Option<CallStorage>,
        presence: &'call [bool],
        out_destinations: &'call [OutDestination],
        result_initialized: bool,
        references: u64,
    ) -> RuntimeResult<Self> {
        let size = usize::from(signature.parms_size);
        if parameters.len < size || (size != 0 && parameters.address.is_null()) {
            return Err(RuntimeError::new("native call parameter storage is too small or null"));
        }
        if presence.len() != shape.argument_count {
            return Err(RuntimeError::new("native call presence length mismatch"));
        }
        match (shape.return_field, result) {
            (Some(field), Some(storage)) => {
                if storage.address.is_null() || storage.len < field.element_size * field.array_dim {
                    return Err(RuntimeError::new("native call result storage is too small or null"));
                }
            }
            (None, Some(_)) => return Err(RuntimeError::new("native call void result mismatch")),
            _ => {}
        }
        let call = Self {
            references,
            iteration: None,
            outputs_live: Cell::new(false),
            caller: None,
            trace_scope_open: false,
            signature,
            parameters,
            result,
            locals: None,
            presence,
            defaults_resolved: Cell::new(0),
            out_destinations,
            shape,
            result_initialized: Cell::new(result_initialized),
            result_sink: None,
            _storage: PhantomData,
        };
        let mut previous = None;
        for destination in out_destinations {
            if previous.is_some_and(|ordinal| destination.argument <= ordinal) {
                return Err(RuntimeError::new("native call out destinations are not in argument order"));
            }
            let field = call.argument_field(destination.argument)?;
            let by_reference = destination.argument < 64 && references & (1 << destination.argument) != 0;
            if (field.property_flags & CPF_OUT_PARM == 0 && !by_reference) || !presence[destination.argument]
            {
                return Err(RuntimeError::new("native call destination is not a present out argument"));
            }
            let size = field.element_size * field.array_dim;
            if destination.storage.address.is_null() || destination.storage.len < size {
                return Err(RuntimeError::new("native call out storage is too small or null"));
            }
            if (field.kind == "Core.BoolProperty") != (destination.bit_mask != 0)
                || (destination.bit_mask != 0 && !destination.bit_mask.is_power_of_two())
            {
                return Err(RuntimeError::new("native call out destination mask mismatch"));
            }
            previous = Some(destination.argument);
        }
        Ok(call)
    }

    /// Borrows the call owner's initialized complete function storage.
    ///
    /// # Safety
    /// Storage has the validated size/alignment, contains initialized property
    /// values and stays rooted until parameter copyback and local destruction.
    /// The owner transfers the prefix's value ownership, not a second owned copy.
    pub(crate) unsafe fn for_local_storage<'stage>(
        &'stage self,
        storage: CallStorage,
        result_sink: &'stage Cell<bool>,
    ) -> RuntimeResult<NativeCall<'stage>> {
        if storage.len != self.signature.properties_size
            || storage.address.is_null()
            || (self.signature.properties_align != 0
                && !(storage.address as usize).is_multiple_of(self.signature.properties_align))
        {
            return Err(RuntimeError::new("native call compiled local storage mismatch"));
        }
        Ok(NativeCall {
            references: self.references,
            iteration: self.iteration,
            outputs_live: Cell::new(self.outputs_live.get()),
            caller: self.caller,
            trace_scope_open: self.trace_scope_open,
            signature: self.signature,
            parameters: CallStorage { address: storage.address, len: usize::from(self.signature.parms_size) },
            result: self.result,
            locals: Some(storage),
            presence: self.presence,
            defaults_resolved: Cell::new(self.defaults_resolved.get()),
            out_destinations: self.out_destinations,
            shape: self.shape,
            result_initialized: Cell::new(self.return_is_initialized()),
            result_sink: Some(result_sink),
            _storage: PhantomData,
        })
    }

    /// Runs a call through a view whose publication sink is owned outside the view.
    /// The sidecar outlives the synchronous callback, including reentrant GC.
    pub(crate) fn with_result_sink<R>(
        &mut self,
        sink: &Cell<bool>,
        body: impl FnOnce(&mut NativeCall<'_>) -> R,
    ) -> R {
        let mut staged = NativeCall {
            references: self.references,
            iteration: self.iteration,
            outputs_live: Cell::new(self.outputs_live.get()),
            caller: self.caller,
            trace_scope_open: self.trace_scope_open,
            signature: self.signature,
            parameters: self.parameters,
            result: self.result,
            locals: self.locals,
            presence: self.presence,
            defaults_resolved: Cell::new(self.defaults_resolved.get()),
            out_destinations: self.out_destinations,
            shape: self.shape,
            result_initialized: Cell::new(self.return_is_initialized()),
            result_sink: Some(sink),
            _storage: PhantomData,
        };
        let outcome = body(&mut staged);
        self.caller = staged.caller;
        self.trace_scope_open = staged.trace_scope_open;
        self.outputs_live.set(staged.outputs_live.get());
        self.defaults_resolved.set(staged.defaults_resolved.get());
        if sink.get() || staged.result_initialized.get() {
            // SAFETY: the callback or another owner published the complete result.
            unsafe {
                self.mark_return_initialized();
            }
        }
        outcome
    }

    /// Whether the effective return already owns an initialized property value.
    ///
    /// Raw managed writers must construct an output-only separate result before
    /// assignment. A return in the parameter prefix is already constructed.
    pub fn return_is_initialized(&self) -> bool {
        self.result.is_none() || self.result_initialized.get() || self.result_sink.is_some_and(Cell::get)
    }

    /// Publishes a raw struct/string/array return after its complete canonical write.
    ///
    /// # Safety
    /// Every element of the effective return property is now initialized and
    /// owns valid canonical values, not a partial or independently destroyed copy.
    pub unsafe fn mark_return_initialized(&self) {
        self.result_initialized.set(true);
        if let Some(sink) = self.result_sink {
            sink.set(true);
        }
    }

    fn note_write(&self, value: CallValue, array_dim: usize) {
        if value == CallValue::Return && array_dim == 1 {
            self.result_initialized.set(true);
            if let Some(sink) = self.result_sink {
                sink.set(true);
            }
        }
    }

    fn read_scalar(
        &self,
        value: CallValue,
        element: usize,
        kinds: &[&str],
        size: usize,
    ) -> RuntimeResult<ValueAddress<'call>> {
        if value == CallValue::Return && self.result.is_some() && !self.result_initialized.get() {
            return Err(RuntimeError::new("native call return is not initialized"));
        }
        self.scalar(value, element, kinds, size)
    }

    /// Returns the borrowed validated signature, including local descriptors.
    pub fn signature(&self) -> &'call ScriptSignature {
        self.signature
    }

    /// Returns the parameter region for the call owner and its GC visitor.
    pub fn parameter_storage(&self) -> CallStorage {
        self.parameters
    }

    /// Returns the separate result region, if one was supplied.
    pub fn result_storage(&self) -> Option<CallStorage> {
        self.result
    }

    /// Returns explicit copyback targets in caller argument order.
    pub fn out_destinations(&self) -> &'call [OutDestination] {
        self.out_destinations
    }

    /// Returns the caller's argument-presence flags in descriptor order.
    pub fn presence(&self) -> &'call [bool] {
        self.presence
    }

    /// Reports whether an argument was supplied, independently of its value.
    pub fn is_present(&self, argument: usize) -> RuntimeResult<bool> {
        self.presence
            .get(argument)
            .copied()
            .ok_or_else(|| RuntimeError::new("native call argument index out of range"))
    }

    /// The calling script function, if the owner or compiled caller recorded one.
    pub fn caller(&self) -> Option<NativeCaller> {
        self.caller
    }

    /// Installs the interpreted foreach loop host. The call owner does this; a compiled caller has none.
    pub fn set_iteration(&mut self, host: IterationHost<'call>) {
        self.iteration = Some(host);
    }

    /// The foreach host, if the caller is an interpreted `foreach`. `Copy`, so a handler's step
    /// closure may keep borrowing `call` mutably. Taking it marks the call `outputs_live`: the
    /// handler writes the caller's out lvalues at every step, so the owner skips slot copyback.
    pub fn iteration_host(&self) -> Option<IterationHost<'call>> {
        if self.iteration.is_some() {
            self.outputs_live.set(true);
        }
        self.iteration
    }

    /// Whether the handler publishes out values live (iterators), making owner copyback wrong.
    pub fn outputs_live(&self) -> bool {
        self.outputs_live.get()
    }

    /// Records the compiled caller's identity before `execute_script_function`.
    pub fn set_caller(&mut self, caller: NativeCaller) {
        self.caller = Some(caller);
    }

    /// Whether the call owner already opened this native's RNG trace scope before the arguments.
    pub fn trace_scope_open(&self) -> bool {
        self.trace_scope_open
    }
    /// Marks the RNG trace scope as opened (and held) by the call owner.
    pub fn set_trace_scope_open(&mut self) {
        self.trace_scope_open = true;
    }

    /// Address of an argument's parameter slot, for a native's omitted-optional default hook.
    pub(crate) fn argument_slot(&self, argument: usize) -> RuntimeResult<*mut u8> {
        let field = self.argument_field(argument)?;
        Ok(unsafe { self.parameters.address.add(field.offset) })
    }

    /// Whether an omitted optional's default was already resolved at its own position.
    pub fn default_is_resolved(&self, argument: usize) -> bool {
        argument < 64 && self.defaults_resolved.get() & (1 << argument) != 0
    }

    pub(crate) fn mark_default_resolved(&self, argument: usize) -> RuntimeResult<()> {
        if argument >= 64 {
            return Err(RuntimeError::new("native call argument has no default-resolution flag"));
        }
        self.defaults_resolved.set(self.defaults_resolved.get() | 1 << argument);
        Ok(())
    }

    fn argument_field(&self, argument: usize) -> RuntimeResult<&'call ScriptFieldDescriptor> {
        if argument >= self.shape.argument_count {
            return Err(RuntimeError::new("native call argument index out of range"));
        }
        if self.shape.contiguous_arguments {
            return Ok(&self.signature.fields[argument]);
        }
        self.signature
            .fields
            .iter()
            .filter(|field| {
                field.property_flags & CPF_PARM != 0 && field.property_flags & CPF_RETURN_PARM == 0
            })
            .nth(argument)
            .ok_or_else(|| RuntimeError::new("native call argument index out of range"))
    }

    /// Returns an element's checked raw address and its reflected descriptor.
    ///
    /// The pointer is valid only while this call's owner keeps the storage alive.
    /// Dereferencing it requires the property's own construction, type, aliasing,
    /// and reentry rules; in particular, do not retain a mutable reference across
    /// a callback. This is also the access path for structs, strings and arrays.
    pub fn value_address(&self, value: CallValue, element: usize) -> RuntimeResult<ValueAddress<'call>> {
        let field = match value {
            CallValue::Argument(index) => self.argument_field(index)?,
            CallValue::Return => {
                self.shape.return_field.ok_or_else(|| RuntimeError::new("native call has no return value"))?
            }
            CallValue::Local(index) => self
                .signature
                .fields
                .get(index)
                .filter(|field| field.property_flags & CPF_PARM == 0)
                .ok_or_else(|| RuntimeError::new("native call local field index out of range"))?,
        };
        if element >= field.array_dim {
            return Err(RuntimeError::new("native call array index out of range"));
        }
        let (storage, base_offset) = match (value, self.result) {
            (CallValue::Return, Some(result)) => (result, 0),
            (CallValue::Local(_), _) => (
                self.locals
                    .ok_or_else(|| RuntimeError::new("native call has no initialized local storage"))?,
                field.offset,
            ),
            _ => (self.parameters, field.offset),
        };
        let offset = base_offset + element * field.element_size;
        // SAFETY: construction validated the entire property extent within this
        // storage; element is within the reflected array dimension.
        let address = unsafe { storage.address.add(offset) };
        Ok(ValueAddress { field, address, extent: field.element_size })
    }

    fn scalar(
        &self,
        value: CallValue,
        element: usize,
        kinds: &[&str],
        size: usize,
    ) -> RuntimeResult<ValueAddress<'call>> {
        let slot = self.value_address(value, element)?;
        if !kinds.contains(&slot.field.kind) || slot.extent != size {
            return Err(RuntimeError::new("native call value kind or width mismatch"));
        }
        Ok(slot)
    }

    /// Reads a byte parameter or return element.
    pub fn byte(&self, value: CallValue, element: usize) -> RuntimeResult<u8> {
        let slot = self.read_scalar(value, element, &["Core.ByteProperty"], 1)?;
        // SAFETY: the checked slot is initialized and valid by the constructor contract.
        Ok(unsafe { slot.address.read() })
    }
    /// Writes a byte parameter or return element.
    pub fn set_byte(&mut self, value: CallValue, element: usize, data: u8) -> RuntimeResult<()> {
        let slot = self.scalar(value, element, &["Core.ByteProperty"], 1)?;
        // SAFETY: the checked slot is writable by the constructor contract.
        unsafe { slot.address.write(data) };
        self.note_write(value, slot.field.array_dim);
        Ok(())
    }
    /// Reads a signed integer parameter or return element.
    pub fn int(&self, value: CallValue, element: usize) -> RuntimeResult<i32> {
        let slot = self.read_scalar(value, element, &["Core.IntProperty"], 4)?;
        // SAFETY: the checked initialized slot may be packed.
        Ok(unsafe { slot.address.cast::<i32>().read_unaligned() })
    }
    /// Writes a signed integer parameter or return element.
    pub fn set_int(&mut self, value: CallValue, element: usize, data: i32) -> RuntimeResult<()> {
        let slot = self.scalar(value, element, &["Core.IntProperty"], 4)?;
        // SAFETY: the checked writable slot may be packed.
        unsafe { slot.address.cast::<i32>().write_unaligned(data) };
        self.note_write(value, slot.field.array_dim);
        Ok(())
    }
    /// Reads a floating-point element without changing its bits.
    pub fn float(&self, value: CallValue, element: usize) -> RuntimeResult<f32> {
        let slot = self.read_scalar(value, element, &["Core.FloatProperty"], 4)?;
        // SAFETY: the checked initialized slot may be packed.
        Ok(unsafe { slot.address.cast::<f32>().read_unaligned() })
    }
    /// Writes a floating-point element without changing its bits.
    pub fn set_float(&mut self, value: CallValue, element: usize, data: f32) -> RuntimeResult<()> {
        let slot = self.scalar(value, element, &["Core.FloatProperty"], 4)?;
        // SAFETY: the checked writable slot may be packed.
        unsafe { slot.address.cast::<f32>().write_unaligned(data) };
        self.note_write(value, slot.field.array_dim);
        Ok(())
    }
    /// Reads the canonical four-byte name representation.
    pub fn name(&self, value: CallValue, element: usize) -> RuntimeResult<[u8; 4]> {
        let slot = self.read_scalar(value, element, &["Core.NameProperty"], 4)?;
        // SAFETY: all byte patterns are valid and the checked slot is initialized.
        Ok(unsafe { slot.address.cast::<[u8; 4]>().read_unaligned() })
    }
    /// Writes the canonical four-byte name representation.
    ///
    /// # Safety
    /// `data` must identify a live name in the owning Core name table.
    pub unsafe fn set_name(&mut self, value: CallValue, element: usize, data: [u8; 4]) -> RuntimeResult<()> {
        let slot = self.scalar(value, element, &["Core.NameProperty"], 4)?;
        // SAFETY: the checked writable slot holds a name value.
        unsafe { slot.address.cast::<[u8; 4]>().write_unaligned(data) };
        self.note_write(value, slot.field.array_dim);
        Ok(())
    }
    /// Reads an object or class pointer from a potentially packed slot.
    pub fn object(&self, value: CallValue, element: usize) -> RuntimeResult<*mut UObject> {
        let slot = self.read_scalar(
            value,
            element,
            &["Core.ObjectProperty", "Core.ClassProperty"],
            size_of::<*mut UObject>(),
        )?;
        // SAFETY: the checked initialized slot contains an object pointer.
        Ok(unsafe { slot.address.cast::<*mut UObject>().read_unaligned() })
    }
    /// Writes an object or class pointer to a potentially packed slot.
    ///
    /// # Safety
    /// A non-null pointer must identify a live, property-compatible object in
    /// the owning Core, and its lifetime and GC reachability must be maintained.
    pub unsafe fn set_object(
        &mut self,
        value: CallValue,
        element: usize,
        data: *mut UObject,
    ) -> RuntimeResult<()> {
        let slot = self.scalar(
            value,
            element,
            &["Core.ObjectProperty", "Core.ClassProperty"],
            size_of::<*mut UObject>(),
        )?;
        // SAFETY: the checked writable slot holds an object pointer.
        unsafe { slot.address.cast::<*mut UObject>().write_unaligned(data) };
        self.note_write(value, slot.field.array_dim);
        Ok(())
    }
    /// Reads the reflected bit from a packed boolean word.
    pub fn boolean(&self, value: CallValue, element: usize) -> RuntimeResult<bool> {
        let slot = self.read_scalar(value, element, &["Core.BoolProperty"], 4)?;
        if slot.field.bit_mask == 0 {
            return Err(RuntimeError::new("native call bool has no mask"));
        }
        // SAFETY: the checked initialized slot holds a packed boolean word.
        let word = unsafe { slot.address.cast::<u32>().read_unaligned() };
        Ok(if value == CallValue::Return && self.result.is_some() {
            word != 0
        } else {
            word & slot.field.bit_mask != 0
        })
    }
    /// Changes only the reflected bit of a packed boolean word.
    pub fn set_boolean(&mut self, value: CallValue, element: usize, data: bool) -> RuntimeResult<()> {
        let slot = self.scalar(value, element, &["Core.BoolProperty"], 4)?;
        // ProcessInternal's separate UBOOL result is a whole 0/1 word, not the
        // reflected property's bit in a packed local/parameter word.
        if value == CallValue::Return && self.result.is_some() {
            unsafe {
                slot.address.cast::<u32>().write_unaligned(u32::from(data));
            }
            self.note_write(value, slot.field.array_dim);
            return Ok(());
        }
        let mask = slot.field.bit_mask;
        if mask == 0 {
            return Err(RuntimeError::new("native call bool has no mask"));
        }
        // SAFETY: this is an initialized packed local/parameter word.
        unsafe {
            let address = slot.address.cast::<u32>();
            let old = address.read_unaligned();
            address.write_unaligned((old & !mask) | if data { mask } else { 0 });
        }
        self.note_write(value, slot.field.array_dim);
        Ok(())
    }

    /// Reads the canonical three-float Vector, preserving component bits.
    pub fn vector(&self, value: CallValue, element: usize) -> RuntimeResult<hp2_abi::FVector> {
        let slot =
            self.read_scalar(value, element, &["Core.StructProperty"], size_of::<hp2_abi::FVector>())?;
        if !slot
            .field
            .type_identity
            .is_some_and(|identity| identity.eq_ignore_ascii_case("Core.Object.Vector"))
        {
            return Err(RuntimeError::new("native call value is not a Vector"));
        }
        // SAFETY: this initialized, checked struct contains exactly three floats.
        Ok(unsafe { slot.address.cast::<hp2_abi::FVector>().read_unaligned() })
    }

    /// Writes a complete Vector, publishing a separate output-only result.
    pub fn set_vector(
        &mut self,
        value: CallValue,
        element: usize,
        data: hp2_abi::FVector,
    ) -> RuntimeResult<()> {
        let slot = self.scalar(value, element, &["Core.StructProperty"], size_of::<hp2_abi::FVector>())?;
        if !slot
            .field
            .type_identity
            .is_some_and(|identity| identity.eq_ignore_ascii_case("Core.Object.Vector"))
        {
            return Err(RuntimeError::new("native call value is not a Vector"));
        }
        // SAFETY: Vector has no managed fields; its complete packed value is writable.
        unsafe {
            slot.address.cast::<hp2_abi::FVector>().write_unaligned(data);
        }
        self.note_write(value, slot.field.array_dim);
        Ok(())
    }

    /// Reads a string parameter or initialized return as a UTF-32 snapshot up to its first NUL.
    pub fn string(&self, value: CallValue, element: usize) -> RuntimeResult<Vec<u32>> {
        let slot = self.read_scalar(
            value,
            element,
            &["Core.StrProperty"],
            size_of::<hp2_abi::engine::generated::TArrayRaw>(),
        )?;
        // SAFETY: the checked initialized slot holds a canonical FString header.
        let header = unsafe { slot.address.cast::<hp2_abi::engine::generated::TArrayRaw>().read_unaligned() };
        if header.num <= 0 || header.data.is_null() {
            return Ok(Vec::new());
        }
        // SAFETY: a non-empty canonical FString owns `num` four-byte TCHAR units.
        let units = unsafe { std::slice::from_raw_parts(header.data.cast::<u32>(), header.num as usize) };
        Ok(units.iter().copied().take_while(|&unit| unit != 0).collect())
    }
    /// Replaces a string parameter/return with `text`, truncated at its first NUL.
    ///
    /// A separate output-only result is constructed immediately before assignment.
    pub fn set_string(&mut self, value: CallValue, element: usize, text: &[u32]) -> RuntimeResult<()> {
        let slot = self.scalar(
            value,
            element,
            &["Core.StrProperty"],
            size_of::<hp2_abi::engine::generated::TArrayRaw>(),
        )?;
        if value == CallValue::Return && !self.return_is_initialized() {
            // SAFETY: output-only return storage is writable and owns no prior value.
            unsafe {
                slot.address
                    .cast::<hp2_abi::engine::generated::TArrayRaw>()
                    .write_unaligned(std::mem::zeroed());
            }
        }
        crate::core_vm::write_string(slot.address.cast(), text)?;
        self.note_write(value, slot.field.array_dim);
        Ok(())
    }
    /// Replaces a string parameter/return with an exact raw FString image (the image length is
    /// the element count, so a constant `""` stays zero-element), as the interpreter's string
    /// assignment does.
    pub fn set_string_image(&mut self, value: CallValue, element: usize, image: &[u32]) -> RuntimeResult<()> {
        let slot = self.scalar(
            value,
            element,
            &["Core.StrProperty"],
            size_of::<hp2_abi::engine::generated::TArrayRaw>(),
        )?;
        if value == CallValue::Return && !self.return_is_initialized() {
            // SAFETY: output-only return storage is writable and owns no prior value.
            unsafe {
                slot.address
                    .cast::<hp2_abi::engine::generated::TArrayRaw>()
                    .write_unaligned(std::mem::zeroed());
            }
        }
        // SAFETY: the checked slot is a constructed FString; the image is a separate snapshot.
        unsafe {
            crate::script_aot::wr_str(slot.address, image)?;
        }
        self.note_write(value, slot.field.array_dim);
        Ok(())
    }
}
