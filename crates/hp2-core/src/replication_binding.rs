//! Compiled replication-condition catalogs selected by original class identity.
//!
//! A replication block compiles each `reliable if (...)` condition into a bytecode
//! expression stored in the declaring class script. Properties and functions keep the
//! serialized offset of that expression. A compiled predicate replaces evaluating the
//! stored bytes; the offset remains the original identity so archives, caches and
//! callers are unchanged.
//!
//! Descriptors are keyed by `(package SHA-256, zero-based linker class row, rep offset)`.
//! Relocated in-memory script bytes cannot be hashed against the original package, so a
//! descriptor instead carries a canonical fingerprint of the linked expression: every
//! token and scalar operand byte plus the canonical path of every referenced property,
//! class, object and name. It is validated once per class lifetime, never per call.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::expression_archive::{self, ExpressionOps, Hp2ExprOperand};
use crate::fast_hash::FastMap;
use hp2_abi::engine::generated::{UClass, UObject, UStruct};
use std::cell::{Cell, RefCell};

/// Handwritten predicate for one original replication condition.
///
/// It reads canonical actor storage only; role swapping, owner gates and the
/// per-channel cache stay with the callers of `CoreAccess::eval_rep_condition`.
pub type ReplicationPredicate = unsafe fn(&ReplicationSite<'_>) -> RuntimeResult<u32>;

/// Audited original replication condition. Class rows are zero-based linker rows.
#[derive(Clone, Copy, Debug)]
pub struct ReplicationBindingDescriptor {
    /// `Package.Class` identity of the class whose script holds the expression.
    pub identity: &'static str,
    pub package_sha256: [u8; 32],
    pub class_export_index: i32,
    /// Serialized `UProperty::RepOffset` / `UFunction::RepOffset` of the expression.
    pub rep_offset: i32,
    /// Size of the relocated class script holding the expression.
    pub class_script_size: i32,
    /// Size of the relocated expression, from its first to its last operand byte.
    pub expression_len: i32,
    /// [`ConditionFingerprint::expression_sha256`] of the audited original.
    pub expression_sha256: [u8; 32],
    pub predicate: ReplicationPredicate,
}

/// The call site of one predicate invocation.
pub struct ReplicationSite<'a> {
    access: CoreAccess<'a>,
    object: *mut UObject,
    owner_class: *mut UClass,
}

impl<'a> ReplicationSite<'a> {
    pub fn access(&self) -> CoreAccess<'a> {
        self.access
    }

    /// The replicated actor; an instance of the declaring class.
    pub fn object(&self) -> *mut UObject {
        self.object
    }

    /// Reports an `Accessed None` context exactly where the stored expression would,
    /// then lets the predicate continue with the zero value the original produced.
    ///
    /// `pc` is the offset inside the declaring class script where the original cursor
    /// rests when it reports; `property` is the context property name.
    ///
    /// # Safety
    /// The declaring class remains live for the duration of the call.
    pub unsafe fn accessed_none(&self, pc: i32, property: &str) -> RuntimeResult<()> {
        let mut text: Vec<u32> = "Accessed None: ".chars().map(u32::from).collect();
        text.extend(property.chars().map(u32::from));
        crate::script_diagnostics::log_with_context(self.access, "Log", &text, || {
            (self.object, self.owner_class.cast::<UStruct>(), pc as u32)
        })
    }
}

#[derive(Clone, Default)]
pub(crate) struct ReplicationRegistry {
    catalogs: Vec<&'static [ReplicationBindingDescriptor]>,
    conditions: FastMap<([u8; 32], i32, i32), &'static ReplicationBindingDescriptor>,
}

impl ReplicationRegistry {
    pub(crate) fn is_empty(&self) -> bool {
        self.conditions.is_empty()
    }

    pub(crate) fn install(&mut self, catalog: &'static [ReplicationBindingDescriptor]) -> RuntimeResult<()> {
        for descriptor in catalog {
            if descriptor.class_export_index < 0
                || descriptor.rep_offset < 0
                || descriptor.expression_len <= 0
                || descriptor
                    .rep_offset
                    .checked_add(descriptor.expression_len)
                    .is_none_or(|end| end > descriptor.class_script_size)
                || descriptor.identity.split('.').count() != 2
            {
                return Err(RuntimeError::new(
                    "Invalid compiled replication identity or original expression",
                )
                .with_context(descriptor.identity));
            }
            let key = (descriptor.package_sha256, descriptor.class_export_index, descriptor.rep_offset);
            if self.conditions.insert(key, descriptor).is_some() {
                return Err(RuntimeError::new("Duplicate compiled replication original condition")
                    .with_context(descriptor.identity));
            }
        }
        self.catalogs.push(catalog);
        Ok(())
    }

    pub(crate) fn verify_package(&self, package: &str, digest: [u8; 32]) -> RuntimeResult<()> {
        let mut known = false;
        for catalog in &self.catalogs {
            for descriptor in *catalog {
                if descriptor
                    .identity
                    .split('.')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(package))
                {
                    known = true;
                    if descriptor.package_sha256 == digest {
                        return Ok(());
                    }
                }
            }
        }
        if known {
            Err(RuntimeError::new("Unsupported compiled replication package profile").with_context(package))
        } else {
            Ok(())
        }
    }

    fn select(
        &self,
        digest: [u8; 32],
        row: i32,
        offset: i32,
    ) -> Option<&'static ReplicationBindingDescriptor> {
        self.conditions.get(&(digest, row, offset)).copied()
    }
}

/// Registry plus the once-per-class-lifetime validation cache.
#[derive(Default)]
pub(crate) struct ReplicationRuntime {
    pub(crate) registry: ReplicationRegistry,
    pub(crate) epoch: Cell<u64>,
    validated: RefCell<FastMap<(usize, i32), Validated>>,
}

#[derive(Clone, Copy)]
struct Validated {
    reflection_epoch: u64,
    catalog_epoch: u64,
    descriptor: &'static ReplicationBindingDescriptor,
}

impl ReplicationRuntime {
    pub(crate) fn invalidate(&self) {
        self.epoch.set(self.epoch.get().wrapping_add(1));
        self.validated.borrow_mut().clear();
    }
}

/// Canonical identity of one linked replication expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConditionFingerprint {
    pub package_sha256: [u8; 32],
    pub class_export_index: i32,
    pub class_script_size: i32,
    pub expression_len: i32,
    pub expression_sha256: [u8; 32],
}

/// Hashes a linked expression into a stable stream: operand kinds and raw bytes for
/// scalars, canonical object paths for object-table references, text for names.
struct Canonical<'access, 'script> {
    access: CoreAccess<'access>,
    script: &'script [u8],
    position: Cell<i32>,
    stream: RefCell<Vec<u8>>,
}

impl Canonical<'_, '_> {
    fn operand(&self, offset: i32, width: usize) -> RuntimeResult<&[u8]> {
        let start =
            usize::try_from(offset).map_err(|_| RuntimeError::new("Negative replication operand offset"))?;
        self.script
            .get(
                start
                    ..start
                        .checked_add(width)
                        .ok_or_else(|| RuntimeError::new("Replication operand overflow"))?,
            )
            .ok_or_else(|| RuntimeError::new("Replication operand outside script"))
    }

    fn push_units(&self, units: &[u32]) {
        let mut stream = self.stream.borrow_mut();
        stream.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for unit in units {
            stream.extend_from_slice(&unit.to_le_bytes());
        }
    }
}

impl ExpressionOps for Canonical<'_, '_> {
    type Error = RuntimeError;

    unsafe fn transfer(&self, code: *mut i32, kind: Hp2ExprOperand) -> RuntimeResult<bool> {
        use Hp2ExprOperand::*;
        let offset = unsafe { code.read() };
        let width = match kind {
            ExprByte => 1,
            ExprWord => 2,
            _ => 4,
        };
        let bytes = self.operand(offset, width)?;
        self.stream.borrow_mut().push(kind as u8);
        let mut none = false;
        match kind {
            ExprByte | ExprWord | ExprInt | ExprFloat => self.stream.borrow_mut().extend_from_slice(bytes),
            ExprProperty | ExprStruct | ExprClass | ExprObject => {
                let index = i32::from_ne_bytes(bytes.try_into().expect("four-byte operand"));
                if index == -1 {
                    self.stream.borrow_mut().push(0);
                } else {
                    let object = self.access.object_at(index);
                    if object.is_null() {
                        return Err(RuntimeError::new("Invalid replication metadata index"));
                    }
                    self.stream.borrow_mut().push(1);
                    // SAFETY: the object table published this live canonical object.
                    self.push_units(&unsafe { self.access.object_path_text(object)? });
                }
            }
            ExprName => {
                let index = i32::from_ne_bytes(bytes.try_into().expect("four-byte operand"));
                none = index == 0;
                self.push_units(&self.access.name_text(index)?);
            }
        }
        let next = offset + width as i32;
        unsafe {
            code.write(next);
        }
        self.position.set(next);
        Ok(none)
    }

    unsafe fn read_script(&self, offset: i32, width: i32) -> RuntimeResult<u32> {
        Ok(match width {
            1 => u32::from(self.operand(offset, 1)?[0]),
            2 => u32::from(u16::from_ne_bytes(self.operand(offset, 2)?.try_into().expect("word operand"))),
            4 => u32::from_ne_bytes(self.operand(offset, 4)?.try_into().expect("four-byte operand")),
            _ => return Err(RuntimeError::new("Invalid replication scan operand width")),
        })
    }
    fn version(&self) -> i32 {
        i32::MAX
    }
    fn tell(&self) -> RuntimeResult<i32> {
        Ok(self.position.get())
    }
    fn seek(&self, position: i32) -> RuntimeResult<()> {
        self.position.set(position);
        Ok(())
    }
    fn teleporter(&self) -> RuntimeResult<bool> {
        Ok(false)
    }
    fn scope<F: FnMut() -> RuntimeResult<u8>>(&self, mut body: F) -> RuntimeResult<u8> {
        body()
    }
    fn debug_lookahead<F: FnOnce() -> RuntimeResult<i32>>(&self, body: F) -> RuntimeResult<i32> {
        if self.position.get() as usize == self.script.len() { Ok(-1) } else { body() }
    }
    fn check_alignment(&self, code: i32) -> RuntimeResult<()> {
        if code & 3 == 0 { Ok(()) } else { Err(RuntimeError::new("Unaligned replication label table")) }
    }
    fn bad_token(&self, _: u8) -> RuntimeResult<()> {
        Err(RuntimeError::new("Invalid replication expression token"))
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    use crate::sha256::{self, Sha256Context};
    use std::mem::MaybeUninit;
    // SAFETY: all members of the context are integers or integer arrays.
    let mut context = unsafe { MaybeUninit::<Sha256Context>::zeroed().assume_init() };
    let mut digest = [0u8; 32];
    // SAFETY: chunks are live and disjoint from the writable context; `digest` has 32 bytes.
    unsafe {
        sha256::init(&mut context);
        for chunk in bytes.chunks(65536) {
            sha256::update(&mut context, chunk.as_ptr(), chunk.len() as u32);
        }
        sha256::final_digest(digest.as_mut_ptr(), &mut context);
    }
    digest
}

/// Computes the canonical fingerprint of the expression at `rep_offset` in `owner_class`.
///
/// # Safety
/// `owner_class` is a live canonical class whose script and metadata stay stable.
pub unsafe fn condition_fingerprint(
    access: CoreAccess<'_>,
    owner_class: *mut UClass,
    rep_offset: i32,
) -> RuntimeResult<ConditionFingerprint> {
    if !access.contains_object(owner_class) {
        return Err(RuntimeError::new("Replication owner is not a canonical class"));
    }
    unsafe {
        access.verify_script_node_profile(owner_class.cast())?;
    }
    let origin = access.script_object_origin(owner_class.cast())?;
    let Some((package, row)) = origin.frozen_export() else {
        return Err(RuntimeError::new("Compiled replication requires a frozen original class"));
    };
    // SAFETY: the canonical class owns this script array; fields may be unaligned.
    let script = unsafe { std::ptr::addr_of!((*owner_class.cast::<UStruct>()).script).read_unaligned() };
    if script.data.is_null() || rep_offset < 0 || rep_offset >= script.num {
        return Err(RuntimeError::new("Replication condition offset is outside reflected script"));
    }
    // SAFETY: `data` addresses `num` initialized relocated script bytes.
    let bytes = unsafe { std::slice::from_raw_parts(script.data.cast::<u8>(), script.num as usize) };
    let end = access.runtime_expression_end(bytes, rep_offset)?;
    if end <= rep_offset || end > script.num {
        return Err(RuntimeError::new("Replication condition has no bounded expression"));
    }
    let canonical = Canonical {
        access,
        script: &bytes[..end as usize],
        position: Cell::new(rep_offset),
        stream: RefCell::new(Vec::new()),
    };
    let mut cursor = rep_offset;
    // SAFETY: the adapter bounds every operand and writes only the local cursor.
    unsafe {
        expression_archive::scan_runtime_with(&raw mut cursor, &canonical)?;
    }
    if cursor != end {
        return Err(RuntimeError::new("Replication condition scan differs from its expression end"));
    }
    Ok(ConditionFingerprint {
        package_sha256: package.sha256(),
        class_export_index: row,
        class_script_size: script.num,
        expression_len: end - rep_offset,
        expression_sha256: sha256(&canonical.stream.borrow()),
    })
}

impl CoreAccess<'_> {
    /// Installs original replication conditions before their packages are loaded.
    pub fn install_compiled_replication(
        self,
        catalog: &'static [ReplicationBindingDescriptor],
    ) -> RuntimeResult<()> {
        let runtime = self.script_runtime();
        let mut candidate = runtime.replication.borrow().registry.clone();
        candidate.install(catalog)?;
        crate::core_loader::visit_loaded_linkers(self, |linker, root| {
            candidate.verify_package(
                &crate::script_runtime::package_name(self, root)?,
                self.linker_package_sha256(linker)?,
            )
        })?;
        runtime.replication.borrow_mut().registry = candidate;
        runtime.replication.borrow().invalidate();
        runtime.invalidate_package_profiles();
        Ok(())
    }

    /// Whether replication conditions are owned by compiled predicates.
    pub fn has_compiled_replication(self) -> bool {
        !self.script_runtime().replication.borrow().registry.is_empty()
    }

    /// Evaluates one replication condition through its registered predicate.
    ///
    /// An unregistered or tampered condition is an explicit error; the bytecode is
    /// never executed as a fallback.
    ///
    /// # Safety
    /// `object` and `owner_class` are live canonical records.
    pub(crate) unsafe fn eval_compiled_replication(
        self,
        object: *mut UObject,
        owner_class: *mut UClass,
        rep_offset: i32,
    ) -> RuntimeResult<u32> {
        let runtime = self.script_runtime();
        let reflection_epoch = self.reflection_epoch();
        let key = (owner_class as usize, rep_offset);
        let catalog_epoch = runtime.replication.borrow().epoch.get();
        let cached = runtime.replication.borrow().validated.borrow().get(&key).copied();
        let descriptor = match cached {
            Some(valid)
                if valid.reflection_epoch == reflection_epoch && valid.catalog_epoch == catalog_epoch =>
            {
                valid.descriptor
            }
            _ => {
                let descriptor = unsafe { self.validate_replication(owner_class, rep_offset)? };
                runtime.replication.borrow().validated.borrow_mut().insert(
                    key,
                    Validated { reflection_epoch: self.reflection_epoch(), catalog_epoch, descriptor },
                );
                descriptor
            }
        };
        // The predicate casts to the declaring class's ABI layout.
        if !self.contains_object(object)
            || !unsafe { crate::object_model::is_a(object.cast(), owner_class.cast()) }
        {
            return Err(RuntimeError::new("Replication receiver is not an instance of the declaring class")
                .with_context(descriptor.identity));
        }
        let site = ReplicationSite { access: self, object, owner_class };
        unsafe { (descriptor.predicate)(&site) }.map_err(|error| error.with_context(descriptor.identity))
    }

    unsafe fn validate_replication(
        self,
        owner_class: *mut UClass,
        rep_offset: i32,
    ) -> RuntimeResult<&'static ReplicationBindingDescriptor> {
        let fingerprint = unsafe { condition_fingerprint(self, owner_class, rep_offset)? };
        let selected = self.script_runtime().replication.borrow().registry.select(
            fingerprint.package_sha256,
            fingerprint.class_export_index,
            rep_offset,
        );
        let Some(descriptor) = selected else {
            let path = unsafe { self.object_path_text(owner_class.cast())? }
                .into_iter()
                .filter_map(char::from_u32)
                .collect::<String>();
            return Err(RuntimeError::new("Unregistered compiled replication condition")
                .with_context(&format!("{path} offset {rep_offset:#x}")));
        };
        if fingerprint.class_script_size != descriptor.class_script_size
            || fingerprint.expression_len != descriptor.expression_len
            || fingerprint.expression_sha256 != descriptor.expression_sha256
        {
            return Err(RuntimeError::new(
                "Compiled replication condition differs from its audited original",
            )
            .with_context(descriptor.identity));
        }
        Ok(descriptor)
    }
}
