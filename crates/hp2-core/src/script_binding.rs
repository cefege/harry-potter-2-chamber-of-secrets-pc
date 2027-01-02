//! Immutable compiled-script catalogs and cold canonical binding validation.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::core_class_specs::NativeRecordKind;
use crate::script_call::NativeCall;
use hp2_abi::engine::generated::{
    UBoolProperty, UByteProperty, UClassProperty, UField, UFunction, UObject, UObjectProperty, UProperty,
    UStruct, UStructProperty,
};

/// Frame-free entry point for one reviewed compiled script body.
pub type CompiledBody = for<'owner, 'call> unsafe fn(
    CoreAccess<'owner>,
    *mut UObject,
    *mut UFunction,
    &mut NativeCall<'call>,
) -> RuntimeResult<()>;

/// Exact-size local storage selected by generated registry metadata.
pub type CompiledEntry = for<'owner, 'call> unsafe fn(
    CoreAccess<'owner>,
    *mut UObject,
    *mut UFunction,
    &mut NativeCall<'call>,
    CompiledBody,
    crate::script_call::CallOrigin,
    *mut std::ffi::c_void,
) -> RuntimeResult<()>;

/// The original reflected layout of a parameter, return value, or local.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptFieldDescriptor {
    pub identity: &'static str,
    pub kind: &'static str,
    pub offset: usize,
    pub element_size: usize,
    pub array_dim: usize,
    pub property_flags: u64,
    pub bit_mask: u32,
    pub type_identity: Option<&'static str>,
    pub inner: Option<&'static ScriptFieldDescriptor>,
    pub fixed_count: Option<usize>,
}

/// Exact postload function metadata for a compiled body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptSignature {
    pub properties_size: usize,
    pub properties_align: usize,
    pub parms_size: u16,
    pub num_parms: u8,
    pub return_value_offset: u16,
    pub function_flags: u32,
    pub fields: &'static [ScriptFieldDescriptor],
}

/// An audited body and the original package profile from which it was ported.
#[derive(Clone, Copy, Debug)]
pub struct ScriptBindingDescriptor {
    pub identity: &'static str,
    pub package_sha256: [u8; 32],
    /// Offline provenance only: loaded script storage may already be relocated.
    pub body_sha256: [u8; 32],
    pub signature: ScriptSignature,
    /// Canonical receiver properties actually accessed by this body, including inherited fields.
    pub receiver_fields: &'static [ScriptFieldDescriptor],
    pub body: CompiledBody,
    pub entry: CompiledEntry,
}

/// Core-owned catalog; installation is atomic and never modifies reflected functions.
#[derive(Clone, Default, Debug)]
pub struct ScriptBindingRegistry {
    catalogs: Vec<&'static [ScriptBindingDescriptor]>,
}

impl ScriptBindingRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.catalogs.iter().all(|catalog| catalog.is_empty())
    }

    pub fn contains_identity(&self, identity: &str) -> bool {
        self.catalogs
            .iter()
            .any(|catalog| catalog.iter().any(|item| item.identity.eq_ignore_ascii_case(identity)))
    }

    /// An installed package cannot silently execute an unaudited revision.
    pub fn verify_package(&self, package: &str, digest: [u8; 32]) -> RuntimeResult<()> {
        let mut known = false;
        for catalog in &self.catalogs {
            for item in *catalog {
                if item.identity.split('.').next().is_some_and(|name| name.eq_ignore_ascii_case(package)) {
                    known = true;
                    if item.package_sha256 == digest {
                        return Ok(());
                    }
                }
            }
        }
        if known {
            Err(binding_error("unsupported compiled script package profile", package))
        } else {
            Ok(())
        }
    }

    /// Installs a catalog, rejecting duplicate identity/profile pairs atomically.
    /// Different audited package profiles for the same function are permitted.
    pub fn install(&mut self, catalog: &'static [ScriptBindingDescriptor]) -> RuntimeResult<()> {
        for (index, item) in catalog.iter().enumerate() {
            if item.identity.is_empty() || !item.identity.contains('.') {
                return Err(binding_error("invalid compiled binding identity", item.identity));
            }
            let duplicate = |other: &ScriptBindingDescriptor| {
                item.identity.eq_ignore_ascii_case(other.identity)
                    && item.package_sha256 == other.package_sha256
            };
            if catalog[..index].iter().any(duplicate)
                || self.catalogs.iter().any(|entries| entries.iter().any(duplicate))
            {
                return Err(binding_error(
                    "duplicate compiled binding identity and package profile",
                    item.identity,
                ));
            }
        }
        self.catalogs.push(catalog);
        Ok(())
    }

    /// Selects a descriptor without retaining a registry borrow. A known identity
    /// with an unaudited package digest is an error, not an unconverted function.
    pub fn select(
        &self,
        identity: &str,
        package_sha256: [u8; 32],
    ) -> RuntimeResult<Option<&'static ScriptBindingDescriptor>> {
        let mut known = false;
        for catalog in &self.catalogs {
            for item in *catalog {
                if item.identity.eq_ignore_ascii_case(identity) {
                    known = true;
                    if item.package_sha256 == package_sha256 {
                        return Ok(Some(item));
                    }
                }
            }
        }
        if known {
            Err(binding_error("unsupported compiled script package profile", identity))
        } else {
            Ok(None)
        }
    }
}

/// Successful cold validation. Cache only while the owner's metadata epoch is unchanged.
#[derive(Clone, Copy, Debug)]
pub struct ValidatedScriptBinding {
    pub descriptor: &'static ScriptBindingDescriptor,
    pub object_index: i32,
    pub function: *mut UFunction,
    pub metadata_epoch: u64,
    pub(crate) call_shape: crate::script_call::CallShape,
}

impl ValidatedScriptBinding {
    /// The owner must increment its epoch on metadata relink, object removal or
    /// slot reuse, linker replacement, and registry changes, before any lookup.
    pub fn is_current(self, access: CoreAccess<'_>, metadata_epoch: u64) -> bool {
        self.metadata_epoch == metadata_epoch && access.object_at(self.object_index) == self.function.cast()
    }
}

/// A function-owned cold lookup, including a cached genuinely unconverted body.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CachedScriptBinding {
    pub metadata_epoch: u64,
    pub catalog_epoch: u64,
    pub binding: Option<ValidatedScriptBinding>,
}

fn binding_error(message: &str, identity: &str) -> RuntimeError {
    RuntimeError::new(message).with_context(identity)
}

// Validate every outer before asking the shared path formatter to traverse it.
pub(crate) unsafe fn checked_path(access: CoreAccess<'_>, object: *mut UObject) -> RuntimeResult<String> {
    let mut current = object;
    let mut remaining = access.object_count().max(0) as usize;
    while !current.is_null() {
        if remaining == 0 || !access.contains_object(current) {
            return Err(RuntimeError::new("compiled binding has stale or cyclic identity chain"));
        }
        remaining -= 1;
        // SAFETY: membership above establishes a live canonical UObject.
        current = unsafe { (*current).outer.cast() };
    }
    // SAFETY: every object in the outer chain was checked and no callback occurs.
    let units = unsafe { access.object_path_text(object)? };
    units
        .into_iter()
        .map(|unit| {
            char::from_u32(unit)
                .ok_or_else(|| RuntimeError::new("compiled binding identity contains invalid Unicode"))
        })
        .collect()
}

pub(crate) fn is_property(kind: NativeRecordKind) -> bool {
    matches!(
        kind,
        NativeRecordKind::Property
            | NativeRecordKind::ByteProperty
            | NativeRecordKind::IntProperty
            | NativeRecordKind::BoolProperty
            | NativeRecordKind::FloatProperty
            | NativeRecordKind::ObjectProperty
            | NativeRecordKind::ClassProperty
            | NativeRecordKind::NameProperty
            | NativeRecordKind::StringProperty
            | NativeRecordKind::FixedArrayProperty
            | NativeRecordKind::ArrayProperty
            | NativeRecordKind::MapProperty
            | NativeRecordKind::StructProperty
    )
}

// SAFETY: the caller supplies a live object whose metadata is stable.
pub(crate) unsafe fn checked_kind(
    access: CoreAccess<'_>,
    object: *mut UObject,
) -> RuntimeResult<NativeRecordKind> {
    // SAFETY: caller has checked canonical membership.
    let class = unsafe { (*object).class.cast::<UObject>() };
    if !access.contains_object(class) {
        return Err(RuntimeError::new("compiled binding object class is not live"));
    }
    // SAFETY: object and class are canonical and stable for this operation.
    unsafe { access.record_kind(object) }
}

/// Copies a canonical function identity without requiring unrelated packages to have linkers.
///
/// # Safety
/// `function` remains live and its metadata remains stable during this operation.
pub unsafe fn function_identity(access: CoreAccess<'_>, function: *mut UFunction) -> RuntimeResult<String> {
    if !access.contains_object(function) {
        return Err(RuntimeError::new("compiled binding function is not a live canonical object"));
    }
    // SAFETY: canonical membership precedes classification and path traversal.
    if unsafe { checked_kind(access, function.cast())? } != NativeRecordKind::Function {
        return Err(RuntimeError::new("compiled binding object is not a function"));
    }
    unsafe { checked_path(access, function.cast()) }
}

/// Resolve the live function's qualified identity and original loaded package digest.
/// Call before selecting a catalog, including before any script hook can consume it.
///
/// # Safety
/// `function` must remain live and metadata must not mutate during this operation.
pub unsafe fn function_profile(
    access: CoreAccess<'_>,
    function: *mut UFunction,
) -> RuntimeResult<(String, [u8; 32])> {
    // SAFETY: forwarded caller's canonical lifetime and stability contract.
    let identity = unsafe { function_identity(access, function)? };
    let mut root = function.cast::<UObject>();
    // checked_path verified the entire chain and there are no intervening callbacks.
    loop {
        // SAFETY: checked_path established the live outer chain.
        let outer = unsafe { (*root).outer.cast::<UObject>() };
        if outer.is_null() {
            break;
        }
        root = outer;
    }
    if access.requires_frozen_script_profile() {
        let (package, original_row) =
            access.script_object_origin(function.cast())?.frozen_export().ok_or_else(|| {
                binding_error("compiled declaring export has no original provenance", &identity)
            })?;
        let root_name = access.name_text(i32::from_ne_bytes(unsafe { (*root).name }))?;
        if !root_name
            .iter()
            .copied()
            .map(|unit| char::from_u32(unit).map(|character| character.to_ascii_lowercase()))
            .eq(package.name().chars().map(|character| Some(character.to_ascii_lowercase())))
        {
            return Err(binding_error("compiled declaring export has a different package owner", &identity));
        }
        if crate::core_loader::find_package_root(access, i32::from_ne_bytes(unsafe { (*root).name }))? != root
        {
            return Err(binding_error(
                "compiled declaring export has a noncanonical package root",
                &identity,
            ));
        }
        let active = unsafe { (*function.cast::<UObject>())._linker }.cast::<UObject>();
        if !active.is_null() {
            let (linker, row) = unsafe { crate::core_loader::owner_export_identity(access, function.cast()) }
                .map_err(|error| error.with_context(&format!("compiled declaring export {identity}")))?;
            if row != original_row as usize
                || crate::core_loader::linker_frozen_package(access, linker)? != Some(package)
                || crate::core_loader::linker_for_root(access, root) != Some(linker)
            {
                return Err(binding_error(
                    "compiled declaring export has a different package owner",
                    &identity,
                ));
            }
        }
        return Ok((identity, package.sha256()));
    }
    // A matching outer name is insufficient: the declaring function itself must
    // be the canonical export of the package whose original bytes we checked.
    let (linker, _) = unsafe { crate::core_loader::owner_export_identity(access, function.cast()) }
        .map_err(|error| error.with_context(&format!("compiled declaring export {identity}")))?;
    if crate::core_loader::linker_for_root(access, root) != Some(linker) {
        return Err(binding_error("compiled declaring export has a different package owner", &identity));
    }
    let digest = access.linker_package_sha256(linker)?;
    Ok((identity, digest))
}

/// Validate the complete loaded function against a selected immutable descriptor.
///
/// This is a cold operation: store the returned token in the function owner tail,
/// and invalidate it whenever the owner's metadata epoch changes. The package
/// hash authenticates the original bytes; relocated script bytes are never read.
///
/// # Safety
/// `function` and its metadata must stay live and unchanged until this returns.
pub unsafe fn validate_binding(
    access: CoreAccess<'_>,
    function: *mut UFunction,
    descriptor: &'static ScriptBindingDescriptor,
    metadata_epoch: u64,
) -> RuntimeResult<ValidatedScriptBinding> {
    // SAFETY: forwarded caller's lifetime and metadata stability requirements.
    let (identity, digest) = unsafe { function_profile(access, function)? };
    if !identity.eq_ignore_ascii_case(descriptor.identity) {
        return Err(binding_error("compiled script declaring identity mismatch", &identity));
    }
    if digest != descriptor.package_sha256 {
        return Err(binding_error("unsupported compiled script package profile", &identity));
    }
    if descriptor.signature.function_flags & crate::vm_dispatch::FUNC_NATIVE != 0 {
        return Err(binding_error("compiled script body cannot replace a native binding", &identity));
    }
    // SAFETY: function_profile established a canonical UFunction.
    let (index, size, align, parms, count, result, flags, mut field) = unsafe {
        (
            (*function.cast::<UObject>()).index,
            (*function.cast::<UStruct>()).properties_size,
            (*function.cast::<UStruct>()).properties_align,
            (*function).parms_size,
            (*function).num_parms,
            (*function).return_value_offset,
            (*function).function_flags,
            (*function.cast::<UStruct>()).children.cast::<UField>(),
        )
    };
    let signature = descriptor.signature;
    let call_shape = crate::script_call::validate_signature(&signature)?;
    if size < 0
        || align < 0
        || size as usize != signature.properties_size
        || align as usize != signature.properties_align
        || i32::from(parms) > size
        || parms != signature.parms_size
        || count != signature.num_parms
        || result != signature.return_value_offset
        || flags != signature.function_flags
    {
        return Err(binding_error("compiled script function signature mismatch", &identity));
    }
    let mut field_index = 0usize;
    let mut remaining = access.object_count().max(0) as usize;
    while !field.is_null() {
        if remaining == 0 || !access.contains_object(field) {
            return Err(binding_error("compiled script field chain is stale or cyclic", &identity));
        }
        remaining -= 1;
        // SAFETY: membership and stable metadata allow classification first.
        let kind = unsafe { checked_kind(access, field.cast())? };
        if !is_property(kind)
            && !matches!(
                kind,
                NativeRecordKind::Field
                    | NativeRecordKind::Struct
                    | NativeRecordKind::State
                    | NativeRecordKind::Class
                    | NativeRecordKind::Function
                    | NativeRecordKind::Enum
                    | NativeRecordKind::Const
            )
        {
            return Err(binding_error("compiled script field chain contains a non-field", &identity));
        }
        // SAFETY: the checked kind has a UField prefix.
        let (outer, next) = unsafe { ((*field.cast::<UObject>()).outer, (*field).next.cast::<UField>()) };
        if outer == function.cast() && is_property(kind) {
            let expected = signature
                .fields
                .get(field_index)
                .ok_or_else(|| binding_error("compiled script has unexpected declared field", &identity))?;
            // SAFETY: kind establishes a concrete canonical UProperty.
            unsafe {
                validate_field(access, field.cast(), kind, size, expected, 0)?;
            }
            field_index += 1;
        }
        field = next;
    }
    if field_index != signature.fields.len() {
        return Err(binding_error("compiled script is missing declared fields", &identity));
    }
    unsafe {
        validate_receiver_fields(access, function.cast(), descriptor.receiver_fields, &identity)?;
    }
    if access.object_at(index) != function.cast() {
        return Err(binding_error("compiled script function object index mismatch", &identity));
    }
    Ok(ValidatedScriptBinding { descriptor, object_index: index, function, metadata_epoch, call_shape })
}

pub(crate) unsafe fn validate_receiver_fields(
    access: CoreAccess<'_>,
    code_owner: *mut UStruct,
    fields: &[ScriptFieldDescriptor],
    identity: &str,
) -> RuntimeResult<()> {
    if fields.is_empty() {
        return Ok(());
    }
    // Functions and named states use their enclosing class's reflected receiver layout.
    let mut owner = unsafe { (*code_owner.cast::<UObject>()).outer.cast::<UObject>() };
    let mut remaining = access.object_count().max(0) as usize;
    while !owner.is_null() && remaining != 0 {
        if !access.contains_object(owner) {
            return Err(binding_error("compiled script declaring owner is not live", identity));
        }
        remaining -= 1;
        if unsafe { checked_kind(access, owner)? } == NativeRecordKind::Class {
            break;
        }
        owner = unsafe { (*owner).outer.cast::<UObject>() };
    }
    if owner.is_null() || remaining == 0 {
        return Err(binding_error("compiled script declaring class is missing or cyclic", identity));
    }
    for expected in fields {
        let mut class = owner.cast::<UField>();
        let mut class_budget = access.object_count().max(0) as usize;
        let mut found = false;
        while !class.is_null() {
            if class_budget == 0
                || !access.contains_object(class)
                || unsafe { checked_kind(access, class.cast())? } != NativeRecordKind::Class
            {
                return Err(binding_error("compiled script receiver ancestry is stale or cyclic", identity));
            }
            class_budget -= 1;
            let mut child = unsafe { (*class.cast::<UStruct>()).children.cast::<UField>() };
            let mut child_budget = access.object_count().max(0) as usize;
            while !child.is_null() {
                if child_budget == 0 || !access.contains_object(child) {
                    return Err(binding_error(
                        "compiled script receiver field chain is stale or cyclic",
                        identity,
                    ));
                }
                child_budget -= 1;
                let kind = unsafe { checked_kind(access, child.cast())? };
                if !is_property(kind)
                    && !matches!(
                        kind,
                        NativeRecordKind::Field
                            | NativeRecordKind::Struct
                            | NativeRecordKind::State
                            | NativeRecordKind::Class
                            | NativeRecordKind::Function
                            | NativeRecordKind::Enum
                            | NativeRecordKind::Const
                    )
                {
                    return Err(binding_error(
                        "compiled script receiver chain contains a non-field",
                        identity,
                    ));
                }
                let (outer, next) =
                    unsafe { ((*child.cast::<UObject>()).outer, (*child).next.cast::<UField>()) };
                if outer == class.cast()
                    && is_property(kind)
                    && unsafe { checked_path(access, child.cast())? }.eq_ignore_ascii_case(expected.identity)
                {
                    let size = unsafe { (*class.cast::<UStruct>()).properties_size };
                    unsafe {
                        validate_field(access, child.cast(), kind, size, expected, 0)?;
                    }
                    found = true;
                    break;
                }
                child = next;
            }
            if found {
                break;
            }
            class = unsafe { (*class).super_field.cast() };
        }
        if !found {
            return Err(binding_error(
                "compiled script receiver field is not in declaring ancestry",
                expected.identity,
            ));
        }
    }
    Ok(())
}

unsafe fn validate_field(
    access: CoreAccess<'_>,
    property: *mut UProperty,
    kind: NativeRecordKind,
    size: i32,
    expected: &ScriptFieldDescriptor,
    depth: usize,
) -> RuntimeResult<()> {
    if depth >= 64 {
        return Err(RuntimeError::new("compiled script property nesting is too deep"));
    }
    // SAFETY: caller established a canonical property of the indicated kind.
    let (offset, element_size, array_dim, flags, class) = unsafe {
        (
            (*property).offset,
            (*property).element_size,
            (*property).array_dim,
            (*property).property_flags,
            (*property.cast::<UObject>()).class.cast::<UObject>(),
        )
    };
    // SAFETY: caller established the canonical property and stable metadata.
    let identity = unsafe { checked_path(access, property.cast())? };
    if class.is_null() || !access.contains_object(class) {
        return Err(binding_error("compiled script property class is not live", &identity));
    }
    // SAFETY: the class and its validated outer chain are canonical.
    let class_name = unsafe { checked_path(access, class)? };
    if !identity.eq_ignore_ascii_case(expected.identity)
        || !class_name.eq_ignore_ascii_case(expected.kind)
        || offset < 0
        || element_size <= 0
        || array_dim <= 0
        || element_size
            .checked_mul(array_dim)
            .and_then(|bytes| offset.checked_add(bytes))
            .is_none_or(|end| end > size)
        || offset as usize != expected.offset
        || element_size as usize != expected.element_size
        || array_dim as usize != expected.array_dim
        || u64::from(flags) != expected.property_flags
    {
        return Err(binding_error("compiled script field signature mismatch", &identity));
    }
    // SAFETY: the native record kind selects the matching concrete layout.
    let (mask, type_pointer) = unsafe {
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
    if mask != expected.bit_mask || (kind == NativeRecordKind::BoolProperty && !mask.is_power_of_two()) {
        return Err(binding_error("compiled script boolean mask mismatch", &identity));
    }
    if type_pointer.is_null() {
        if expected.type_identity.is_some()
            || matches!(
                kind,
                NativeRecordKind::ObjectProperty
                    | NativeRecordKind::ClassProperty
                    | NativeRecordKind::StructProperty
            )
        {
            return Err(binding_error("compiled script property type mismatch", &identity));
        }
    } else {
        if !access.contains_object(type_pointer) {
            return Err(binding_error("compiled script property type is not live", &identity));
        }
        // SAFETY: the referenced type is a canonical object and its chain is checked.
        let actual = unsafe { checked_path(access, type_pointer.cast())? };
        if !expected.type_identity.is_some_and(|name| actual.eq_ignore_ascii_case(name)) {
            return Err(binding_error("compiled script property type mismatch", &identity));
        }
    }
    // SAFETY: kind selects the matching native array descriptor.
    let (inner, fixed_count) = unsafe {
        match kind {
            NativeRecordKind::ArrayProperty => (
                (*property.cast::<hp2_abi::engine::generated::UArrayProperty>()).inner.cast::<UProperty>(),
                None,
            ),
            NativeRecordKind::FixedArrayProperty => {
                let array = property.cast::<hp2_abi::engine::generated::UFixedArrayProperty>();
                let count = usize::try_from((*array).count).map_err(|_| {
                    binding_error("compiled script fixed array has negative count", &identity)
                })?;
                ((*array).inner.cast::<UProperty>(), Some(count))
            }
            _ => (std::ptr::null_mut(), None),
        }
    };
    if fixed_count != expected.fixed_count {
        return Err(binding_error("compiled script fixed array count mismatch", &identity));
    }
    match (inner.is_null(), expected.inner) {
        (true, None) => {}
        (false, Some(expected_inner)) => {
            if !access.contains_object(inner) {
                return Err(binding_error("compiled script array inner property is not live", &identity));
            }
            // SAFETY: membership precedes the concrete property classification.
            let inner_kind = unsafe { checked_kind(access, inner.cast())? };
            if !is_property(inner_kind) {
                return Err(binding_error("compiled script array inner is not a property", &identity));
            }
            let extent = expected_inner
                .element_size
                .checked_mul(expected_inner.array_dim)
                .and_then(|size| expected_inner.offset.checked_add(size))
                .and_then(|size| i32::try_from(size).ok())
                .ok_or_else(|| binding_error("compiled script array inner extent overflow", &identity))?;
            // SAFETY: inner is canonical property metadata with a bounded expected extent.
            unsafe {
                validate_field(access, inner, inner_kind, extent, expected_inner, depth + 1)?;
            }
        }
        _ => return Err(binding_error("compiled script array inner signature mismatch", &identity)),
    }
    Ok(())
}
