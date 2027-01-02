//! Frame-free native catalogs, declaration lookup and reflected call signatures.
//!
//! A frame-free native is registered as a [`FrameFreeNativeSpec`] and bound onto its
//! reflected `UFunction` as `CanonicalNativeBinding::FrameFree`. Binding follows the same
//! precedence as the frame catalog: Core-owned entries by index, then the nearest declaring
//! ancestor with a matching index and name. Interpreted bytecode reaches the handler
//! through the bridge in `core_vm`; compiled callers reach it through
//! `CoreAccess::execute_script_function`. Neither path gives the handler an `FFrame`.

use crate::canonical_vm_native::{FrameFreeNativeSpec, FrameFreeReference};
use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::core_class_specs::NativeRecordKind;
use crate::fast_hash::FastMap;
use crate::script_binding::{
    ScriptFieldDescriptor, ScriptSignature, checked_kind, checked_path, is_property,
};
use crate::script_call::{CallShape, validate_signature};
use hp2_abi::engine::generated::{
    UArrayProperty, UBoolProperty, UByteProperty, UClassProperty, UField, UFixedArrayProperty, UFunction,
    UObject, UObjectProperty, UProperty, UStruct, UStructProperty,
};
use std::cell::RefCell;
use std::sync::Mutex;

/// Per-owner frame-free registrations and their reflected-metadata caches.
#[derive(Default)]
pub(crate) struct FrameFreeRegistry {
    catalogs: RefCell<Vec<&'static [FrameFreeNativeSpec]>>,
    references: RefCell<Vec<&'static [FrameFreeReference]>>,
    functions: RefCell<FastMap<usize, DeclaredFunction>>,
    signatures: RefCell<FastMap<usize, CachedSignature>>,
}

struct DeclaredFunction {
    epoch: u64,
    index: i32,
    function: *mut UFunction,
}

#[derive(Clone, Copy)]
struct CachedSignature {
    epoch: u64,
    index: i32,
    signature: &'static ScriptSignature,
    shape: CallShape,
}

fn same_identity(a: &FrameFreeNativeSpec, b: &FrameFreeNativeSpec) -> bool {
    a.native_index == b.native_index
        && a.class_name.eq_ignore_ascii_case(b.class_name)
        && a.function_name.eq_ignore_ascii_case(b.function_name)
}

impl<'owner> CoreAccess<'owner> {
    /// Adds one module's frame-free native catalog before its packages are loaded.
    ///
    /// Registration is additive and module-local, unlike the one-shot frame catalog.
    /// Frame-free entries take precedence over a frame entry of equal identity, so a
    /// migrated adapter is removed from its frame slice rather than shadowed. A catalog
    /// registered twice, or an identity already registered, is refused. Functions already
    /// loaded keep their binding; register before the declaring package's postload.
    ///
    /// # Errors
    /// Returns an error for a duplicate catalog or duplicate native identity.
    pub fn register_frame_free_natives(self, catalog: &'static [FrameFreeNativeSpec]) -> RuntimeResult<()> {
        if catalog.is_empty() {
            return Ok(());
        }
        let mut catalogs = self.script_runtime().frame_free.catalogs.borrow_mut();
        if catalogs.iter().any(|existing| {
            std::ptr::eq(existing.as_ptr(), catalog.as_ptr()) && existing.len() == catalog.len()
        }) {
            return Err(RuntimeError::new("Frame-free native catalog is already registered"));
        }
        for (position, spec) in catalog.iter().enumerate() {
            let duplicate = catalog[..position]
                .iter()
                .chain(crate::core_frame_free_natives::CORE_FRAME_FREE_NATIVES.iter())
                .chain(catalogs.iter().flat_map(|existing| existing.iter()))
                .any(|other| same_identity(other, spec));
            if duplicate {
                return Err(RuntimeError::new("Frame-free native identity is already registered")
                    .with_context(&format!("{}.{}", spec.class_name, spec.function_name)));
            }
        }
        catalogs.push(catalog);
        Ok(())
    }

    /// Marks arguments of already registered frame-free natives as caller-lvalue references.
    ///
    /// # Errors
    /// Returns an error for a duplicate table, a spec that is not registered (in a catalog or
    /// Core's table), a duplicate spec, or an empty/out-of-range ordinal set.
    pub fn register_frame_free_references(self, table: &'static [FrameFreeReference]) -> RuntimeResult<()> {
        let runtime = self.script_runtime();
        let catalogs = runtime.frame_free.catalogs.borrow();
        let mut references = runtime.frame_free.references.borrow_mut();
        if references
            .iter()
            .any(|existing| std::ptr::eq(existing.as_ptr(), table.as_ptr()) && existing.len() == table.len())
        {
            return Err(RuntimeError::new("Frame-free reference table is already registered"));
        }
        for (position, entry) in table.iter().enumerate() {
            let registered = crate::core_frame_free_natives::CORE_FRAME_FREE_NATIVES
                .iter()
                .chain(catalogs.iter().flat_map(|catalog| catalog.iter()))
                .any(|spec| std::ptr::eq(spec, entry.spec));
            let duplicate = table[..position]
                .iter()
                .chain(references.iter().flat_map(|existing| existing.iter()))
                .any(|other| std::ptr::eq(other.spec, entry.spec));
            if !registered || duplicate || entry.arguments == 0 {
                return Err(RuntimeError::new("Frame-free reference entry is invalid")
                    .with_context(&format!("{}.{}", entry.spec.class_name, entry.spec.function_name)));
            }
        }
        references.push(table);
        Ok(())
    }

    /// Caller-lvalue reference ordinals of a native (0 when none).
    pub(crate) fn frame_free_reference_mask(self, spec: &'static FrameFreeNativeSpec) -> u64 {
        let references = self.script_runtime().frame_free.references.borrow();
        references
            .iter()
            .flat_map(|table| table.iter())
            .find(|entry| std::ptr::eq(entry.spec, spec))
            .map_or(0, |entry| entry.arguments)
    }

    /// Registered catalogs in registration order; a cold-path snapshot.
    pub(crate) fn frame_free_catalogs(self) -> Vec<&'static [FrameFreeNativeSpec]> {
        self.script_runtime().frame_free.catalogs.borrow().clone()
    }

    /// First registered frame-free entry with this numeric index.
    pub(crate) fn frame_free_native_by_index(self, opcode: u16) -> Option<&'static FrameFreeNativeSpec> {
        let catalogs = self.script_runtime().frame_free.catalogs.borrow();
        for &catalog in catalogs.iter() {
            if let Some(spec) = catalog.iter().find(|spec| spec.native_index == Some(opcode)) {
                return Some(spec);
            }
        }
        None
    }

    /// Core-owned frame-free entry for a numeric index. It outranks Core's frame catalog.
    pub(crate) fn core_frame_free_native_by_index(self, opcode: u16) -> Option<&'static FrameFreeNativeSpec> {
        // The table is sorted by native index (asserted at compile time); interpreted calls
        // look this up on every native dispatch.
        let table = crate::core_frame_free_natives::CORE_FRAME_FREE_NATIVES;
        table.binary_search_by_key(&Some(opcode), |spec| spec.native_index).ok().map(|at| &table[at])
    }

    /// Whether `expected` is the effective frame-free binding for this numeric index.
    ///
    /// Same precedence as `effective_external_vm_native_is`: false when a Core opcode or Core
    /// frame-free entry owns the index; otherwise the first registered frame-free entry with
    /// that index must be `expected`. Invokes no handler and changes no registration.
    #[must_use]
    pub fn effective_frame_free_native_is(self, opcode: u16, expected: &'static FrameFreeNativeSpec) -> bool {
        if crate::core_native_catalog::iter().any(|spec| spec.opcode == Some(i32::from(opcode)))
            || self.core_frame_free_native_by_index(opcode).is_some_and(|spec| !std::ptr::eq(spec, expected))
        {
            return false;
        }
        self.core_frame_free_native_by_index(opcode).is_some()
            || self.frame_free_native_by_index(opcode).is_some_and(|spec| std::ptr::eq(spec, expected))
    }

    /// Declaring class name of a numeric native in any frame-free or frame catalog.
    #[cfg(any(test, feature = "script-reference"))]
    pub(crate) fn external_native_class_name(self, opcode: u16) -> Option<&'static str> {
        self.core_frame_free_native_by_index(opcode)
            .or_else(|| self.frame_free_native_by_index(opcode))
            .map(|spec| spec.class_name)
            .or_else(|| {
                self.vm_natives()
                    .unwrap_or(&[])
                    .iter()
                    .find(|spec| spec.native_index == Some(opcode))
                    .map(|spec| spec.class_name)
            })
    }

    /// Finds the reflected declaration of an indexed frame-free native.
    ///
    /// The walk starts at the spec's native class and visits only declaring functions, never
    /// the virtual/state-first lookup. The result is cached until reflection changes.
    ///
    /// # Errors
    /// Returns an error for a named spec or a missing declaration.
    pub(crate) fn declared_native_function(
        self,
        spec: &'static FrameFreeNativeSpec,
    ) -> RuntimeResult<*mut UFunction> {
        let index = spec.native_index.ok_or_else(|| {
            RuntimeError::new("Named frame-free native has no numeric declaration")
                .with_context(spec.function_name)
        })?;
        let key = std::ptr::from_ref(spec) as usize;
        let epoch = self.reflection_epoch();
        if let Some(cached) = self.script_runtime().frame_free.functions.borrow().get(&key)
            && cached.epoch == epoch
            && self.object_at(cached.index) == cached.function.cast()
        {
            return Ok(cached.function);
        }
        let mut class = self.native_class(spec.class_name)?.cast::<UField>();
        let mut class_budget = self.object_count().max(0) as usize;
        while !class.is_null() && class_budget != 0 {
            class_budget -= 1;
            let mut field = unsafe { (*class.cast::<UStruct>()).children.cast::<UField>() };
            let mut budget = self.object_count().max(0) as usize;
            while !field.is_null() && budget != 0 {
                budget -= 1;
                if unsafe { self.record_kind(field.cast())? } == NativeRecordKind::Function
                    && unsafe { (*field.cast::<UFunction>()).i_native } == index
                    && self.object_name_is(field.cast(), spec.function_name)?
                {
                    let function = field.cast::<UFunction>();
                    let object_index = unsafe { (*function.cast::<UObject>()).index };
                    self.script_runtime()
                        .frame_free
                        .functions
                        .borrow_mut()
                        .insert(key, DeclaredFunction { epoch, index: object_index, function });
                    return Ok(function);
                }
                field = unsafe { (*field).next.cast() };
            }
            class = unsafe { (*class).super_field.cast() };
        }
        Err(RuntimeError::new("Missing frame-free native declaration")
            .with_context(&format!("{}.{} ({index})", spec.class_name, spec.function_name)))
    }

    fn object_name_is(self, object: *mut UObject, expected: &str) -> RuntimeResult<bool> {
        let name = self.name_text(i32::from_ne_bytes(unsafe { (*object).name }))?;
        let mut expected = expected.chars();
        for unit in name.into_iter().take_while(|&unit| unit != 0) {
            let Some(want) = expected.next() else {
                return Ok(false);
            };
            if !char::from_u32(unit).is_some_and(|got| got.eq_ignore_ascii_case(&want)) {
                return Ok(false);
            }
        }
        Ok(expected.next().is_none())
    }

    /// Returns the immutable signature derived from a loaded function's reflected parameters.
    ///
    /// Compiled callers pass descriptors whose parameter ABI must match this signature.
    /// The signature is interned for the process, so equal natives share one descriptor.
    ///
    /// # Errors
    /// Returns an error if `function` is not a canonical function or its layout is invalid.
    pub fn reflected_script_signature(
        self,
        function: *mut UFunction,
    ) -> RuntimeResult<&'static ScriptSignature> {
        Ok(self.native_signature(function)?.0)
    }

    pub(crate) fn native_signature(
        self,
        function: *mut UFunction,
    ) -> RuntimeResult<(&'static ScriptSignature, CallShape)> {
        if !self.contains_object(function)
            || unsafe { self.record_kind(function.cast())? } != NativeRecordKind::Function
        {
            return Err(RuntimeError::new("native signature target is not a canonical function"));
        }
        let key = function as usize;
        let lookup = |epoch: u64| {
            self.script_runtime()
                .frame_free
                .signatures
                .borrow()
                .get(&key)
                .copied()
                .filter(|cached| cached.epoch == epoch && self.object_at(cached.index) == function.cast())
        };
        if let Some(cached) = lookup(self.reflection_epoch()) {
            return Ok((cached.signature, cached.shape));
        }
        // The layout is final only after the declaring function has been linked/postloaded.
        unsafe {
            self.conditional_post_load(function.cast())?;
        }
        let epoch = self.reflection_epoch();
        let signature = unsafe { self.build_signature(function)? };
        let shape = validate_signature(signature)?;
        let index = unsafe { (*function.cast::<UObject>()).index };
        self.script_runtime()
            .frame_free
            .signatures
            .borrow_mut()
            .insert(key, CachedSignature { epoch, index, signature, shape });
        Ok((signature, shape))
    }

    unsafe fn build_signature(self, function: *mut UFunction) -> RuntimeResult<&'static ScriptSignature> {
        let (size, align, parms, count, result, flags, mut field) = unsafe {
            (
                (*function.cast::<UStruct>()).properties_size,
                (*function.cast::<UStruct>()).properties_align,
                (*function).parms_size,
                (*function).num_parms,
                (*function).return_value_offset,
                (*function).function_flags,
                (*function.cast::<UStruct>()).children.cast::<UField>(),
            )
        };
        let properties_size = usize::try_from(size)
            .map_err(|_| RuntimeError::new("native function has negative locals size"))?;
        let properties_align =
            usize::try_from(align).ok().filter(|align| align.is_power_of_two()).unwrap_or(1);
        let mut fields = Vec::new();
        let mut remaining = self.object_count().max(0) as usize;
        while !field.is_null() {
            if remaining == 0 || !self.contains_object(field) {
                return Err(RuntimeError::new("native function field chain is stale or cyclic"));
            }
            remaining -= 1;
            let kind = unsafe { checked_kind(self, field.cast())? };
            let (outer, next) = unsafe { ((*field.cast::<UObject>()).outer, (*field).next.cast::<UField>()) };
            if outer == function.cast() && is_property(kind) {
                fields.push(unsafe { self.reflect_field(field.cast(), kind, 0)? });
            }
            field = next;
        }
        Ok(intern_signature(
            ScriptSignature {
                properties_size,
                properties_align,
                parms_size: parms,
                num_parms: count,
                return_value_offset: result,
                function_flags: flags,
                fields: &[],
            },
            fields,
        ))
    }

    unsafe fn reflect_field(
        self,
        property: *mut UProperty,
        kind: NativeRecordKind,
        depth: usize,
    ) -> RuntimeResult<ScriptFieldDescriptor> {
        if depth >= 64 {
            return Err(RuntimeError::new("native property nesting is too deep"));
        }
        let (offset, element_size, array_dim, flags, class) = unsafe {
            (
                (*property).offset,
                (*property).element_size,
                (*property).array_dim,
                (*property).property_flags,
                (*property.cast::<UObject>()).class.cast::<UObject>(),
            )
        };
        if offset < 0 || element_size <= 0 || array_dim <= 0 {
            return Err(RuntimeError::new("native property has an invalid extent"));
        }
        if class.is_null() || !self.contains_object(class) {
            return Err(RuntimeError::new("native property class is not live"));
        }
        let identity = unsafe { checked_path(self, property.cast())? };
        let class_name = unsafe { checked_path(self, class)? };
        let (bit_mask, type_pointer) = unsafe {
            match kind {
                NativeRecordKind::BoolProperty => {
                    ((*property.cast::<UBoolProperty>()).bit_mask, std::ptr::null_mut())
                }
                NativeRecordKind::ByteProperty => (0, (*property.cast::<UByteProperty>()).r#enum),
                NativeRecordKind::ObjectProperty => (0, (*property.cast::<UObjectProperty>()).property_class),
                NativeRecordKind::ClassProperty => (0, (*property.cast::<UClassProperty>()).meta_class),
                NativeRecordKind::StructProperty => (0, (*property.cast::<UStructProperty>()).r#struct),
                _ => (0, std::ptr::null_mut()),
            }
        };
        let type_identity = if type_pointer.is_null() {
            None
        } else {
            if !self.contains_object(type_pointer) {
                return Err(RuntimeError::new("native property type is not live"));
            }
            Some(intern_str(&unsafe { checked_path(self, type_pointer.cast())? }))
        };
        let (inner, fixed_count) = unsafe {
            match kind {
                NativeRecordKind::ArrayProperty => {
                    ((*property.cast::<UArrayProperty>()).inner.cast::<UProperty>(), None)
                }
                NativeRecordKind::FixedArrayProperty => {
                    let array = property.cast::<UFixedArrayProperty>();
                    let count = usize::try_from((*array).count)
                        .map_err(|_| RuntimeError::new("native fixed array has a negative count"))?;
                    ((*array).inner.cast::<UProperty>(), Some(count))
                }
                _ => (std::ptr::null_mut(), None),
            }
        };
        let inner = if inner.is_null() {
            None
        } else {
            if !self.contains_object(inner) {
                return Err(RuntimeError::new("native array inner property is not live"));
            }
            let inner_kind = unsafe { checked_kind(self, inner.cast())? };
            if !is_property(inner_kind) {
                return Err(RuntimeError::new("native array inner is not a property"));
            }
            Some(intern_field(unsafe { self.reflect_field(inner, inner_kind, depth + 1)? }))
        };
        Ok(ScriptFieldDescriptor {
            identity: intern_str(&identity),
            kind: intern_str(&class_name),
            offset: offset as usize,
            element_size: element_size as usize,
            array_dim: array_dim as usize,
            property_flags: u64::from(flags),
            bit_mask,
            type_identity,
            inner,
            fixed_count,
        })
    }
}

// Process-lifetime interners for immutable descriptor metadata. `ScriptSignature` and
// `ScriptFieldDescriptor` borrow `'static` data (generated descriptors do too), so reflected
// natives need the same lifetime. The leak is bounded: every distinct string, field and
// signature is stored once and then reused; nothing is allocated per call.
fn intern_str(text: &str) -> &'static str {
    static STRINGS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut strings = STRINGS.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(existing) = strings.iter().find(|existing| **existing == text) {
        return existing;
    }
    let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
    strings.push(leaked);
    leaked
}

fn intern_field(field: ScriptFieldDescriptor) -> &'static ScriptFieldDescriptor {
    static FIELDS: Mutex<Vec<&'static ScriptFieldDescriptor>> = Mutex::new(Vec::new());
    let mut fields = FIELDS.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(existing) = fields.iter().find(|existing| ***existing == field) {
        return existing;
    }
    let leaked = Box::leak(Box::new(field));
    fields.push(leaked);
    leaked
}

fn intern_signature(header: ScriptSignature, fields: Vec<ScriptFieldDescriptor>) -> &'static ScriptSignature {
    static SIGNATURES: Mutex<Vec<&'static ScriptSignature>> = Mutex::new(Vec::new());
    let mut signatures = SIGNATURES.lock().unwrap_or_else(|poison| poison.into_inner());
    let matches = |existing: &ScriptSignature| {
        existing.properties_size == header.properties_size
            && existing.properties_align == header.properties_align
            && existing.parms_size == header.parms_size
            && existing.num_parms == header.num_parms
            && existing.return_value_offset == header.return_value_offset
            && existing.function_flags == header.function_flags
            && existing.fields == fields.as_slice()
    };
    if let Some(existing) = signatures.iter().find(|existing| matches(existing)) {
        return existing;
    }
    let leaked =
        Box::leak(Box::new(ScriptSignature { fields: Box::leak(fields.into_boxed_slice()), ..header }));
    signatures.push(leaked);
    leaked
}

#[cfg(test)]
#[path = "frame_free_native_tests.rs"]
mod tests;
