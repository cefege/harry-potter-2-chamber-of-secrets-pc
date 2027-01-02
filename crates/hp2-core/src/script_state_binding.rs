//! Immutable native state catalogs selected by original package/export identity.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::core_class_specs::NativeRecordKind;
use crate::fast_hash::FastMap;
use crate::script_binding::{self, ScriptFieldDescriptor};
use crate::script_state_runtime::{NativeStateContinuation, StateBackend};
use hp2_abi::engine::generated::{FStateFrame, UState, UStruct};

/// Audited original state metadata. Export indices are zero-based linker rows.
#[derive(Clone, Copy, Debug)]
pub struct StateBindingDescriptor {
    pub identity: &'static str,
    pub package_sha256: [u8; 32],
    pub export_index: i32,
    /// Offline original-byte provenance; relocated script bytes are not hashed.
    pub body_sha256: [u8; 32],
    pub script_size: i32,
    pub label_table_offset: u16,
    pub probe_mask: u64,
    pub ignore_mask: u64,
    pub state_flags: u32,
    /// Canonical receiver properties accessed by this state, including inherited fields.
    pub receiver_fields: &'static [ScriptFieldDescriptor],
    pub resumes: &'static [NativeStateContinuation],
}

/// A successful layout check belongs to the live state allocation, not its address.
#[derive(Clone, Copy)]
pub(crate) struct CachedStateReceiver {
    descriptor: &'static StateBindingDescriptor,
    metadata_epoch: u64,
    catalog_epoch: u64,
}

#[derive(Clone, Default)]
pub(crate) struct StateBindingRegistry {
    catalogs: Vec<&'static [StateBindingDescriptor]>,
    exports: FastMap<([u8; 32], i32), &'static StateBindingDescriptor>,
}

impl StateBindingRegistry {
    pub(crate) fn is_empty(&self) -> bool {
        self.exports.is_empty()
    }

    pub(crate) fn install(&mut self, catalog: &'static [StateBindingDescriptor]) -> RuntimeResult<()> {
        for descriptor in catalog {
            if descriptor.export_index < 0 || descriptor.identity.split('.').count() != 3 {
                return Err(RuntimeError::new("Invalid compiled state identity or original export"));
            }
            for (index, resume) in descriptor.resumes.iter().enumerate() {
                if resume.legacy_offset < 0
                    || resume.legacy_offset >= descriptor.script_size
                    || descriptor.resumes[..index]
                        .iter()
                        .any(|prior| prior.legacy_offset == resume.legacy_offset)
                {
                    return Err(RuntimeError::new("Invalid or duplicate compiled state resume marker")
                        .with_context(descriptor.identity));
                }
            }
            let key = (descriptor.package_sha256, descriptor.export_index);
            if self.exports.insert(key, descriptor).is_some() {
                return Err(RuntimeError::new("Duplicate compiled state original export")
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
            Err(RuntimeError::new("Unsupported compiled state package profile").with_context(package))
        } else {
            Ok(())
        }
    }

    pub(crate) fn select(&self, digest: [u8; 32], row: i32) -> Option<&'static StateBindingDescriptor> {
        self.exports.get(&(digest, row)).copied()
    }
}

impl CoreAccess<'_> {
    /// # Safety
    /// `node` is a stable canonical state and its reflected layout is stable.
    unsafe fn validate_compiled_state_receiver(
        self,
        node: *mut UState,
        descriptor: &'static StateBindingDescriptor,
    ) -> RuntimeResult<()> {
        let metadata_epoch = self.reflection_epoch();
        let catalog_epoch = self.script_runtime().catalog_epoch();
        // The table borrow never spans validation, which may traverse metadata.
        let cached = unsafe { (&*self.storage()).state_receiver(node.cast()) };
        if cached.is_some_and(|entry| {
            entry.metadata_epoch == metadata_epoch
                && entry.catalog_epoch == catalog_epoch
                && std::ptr::eq(entry.descriptor, descriptor)
        }) {
            return Ok(());
        }
        unsafe {
            script_binding::validate_receiver_fields(
                self,
                node.cast(),
                descriptor.receiver_fields,
                descriptor.identity,
            )?;
        }
        if self.reflection_epoch() == metadata_epoch && self.script_runtime().catalog_epoch() == catalog_epoch
        {
            unsafe {
                (&*self.storage()).cache_state_receiver(
                    node.cast(),
                    CachedStateReceiver { descriptor, metadata_epoch, catalog_epoch },
                );
            }
        }
        Ok(())
    }

    /// # Safety
    /// The live canonical frame/node metadata is stable during this publication.
    /// This binds a known original offset, never a runtime bytecode instruction.
    pub(crate) unsafe fn bind_state_resume(
        self,
        frame: *mut FStateFrame,
        node: *mut UState,
        offset: Option<i32>,
    ) -> RuntimeResult<()> {
        unsafe {
            self.verify_script_node_profile(node.cast())?;
        }
        let origin = self.script_object_origin(node.cast())?;
        let Some((package, row)) = origin.frozen_export() else {
            return Ok(());
        };
        let Some(descriptor) = self.compiled_state_descriptor(package.sha256(), row) else {
            return Ok(());
        };
        if unsafe { self.record_kind(node.cast())? } != NativeRecordKind::State {
            return Err(RuntimeError::new("Compiled state original export is not a state"));
        }
        let metadata_matches = unsafe {
            (*node.cast::<UStruct>()).script.num == descriptor.script_size
                && (*node).label_table_offset == descriptor.label_table_offset
                && (*node).probe_mask == descriptor.probe_mask
                && (*node).ignore_mask == descriptor.ignore_mask
                && (*node).state_flags == descriptor.state_flags
        };
        if !metadata_matches {
            return Err(RuntimeError::new("Compiled state metadata differs from its audited original")
                .with_context(descriptor.identity));
        }
        unsafe {
            self.validate_compiled_state_receiver(node, descriptor)?;
        }
        unsafe {
            (*crate::script_state::execution(frame)).backend = StateBackend::Native(None);
        }
        let Some(offset) = offset else {
            return Ok(());
        };
        let resume =
            descriptor.resumes.iter().find(|resume| resume.legacy_offset == offset).ok_or_else(|| {
                RuntimeError::new("Compiled state has no accepted semantic resume for original offset")
                    .with_context(descriptor.identity)
            })?;
        unsafe {
            (*crate::script_state::execution(frame)).backend = StateBackend::Native(Some(resume));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core_access::{CoreOptions, CoreOwner};
    use crate::name_owner::FindName;
    use hp2_abi::engine::generated::{UField, UObject, UProperty};
    use std::{fs, ptr};

    const FIELD: ScriptFieldDescriptor = ScriptFieldDescriptor {
        identity: "Core.TextBuffer.CacheField",
        kind: "Core.IntProperty",
        offset: 0,
        element_size: 4,
        array_dim: 1,
        property_flags: 0,
        bit_mask: 0,
        type_identity: None,
        inner: None,
        fixed_count: None,
    };
    const BAD_FIELD: ScriptFieldDescriptor = ScriptFieldDescriptor { offset: 4, ..FIELD };
    const MISSING_FIELD: ScriptFieldDescriptor =
        ScriptFieldDescriptor { identity: "Core.TextBuffer.MissingCacheField", ..FIELD };
    const BASE: StateBindingDescriptor = StateBindingDescriptor {
        identity: "Core.TextBuffer.CacheState",
        package_sha256: [0; 32],
        export_index: 0,
        body_sha256: [0; 32],
        script_size: 1,
        label_table_offset: 0,
        probe_mask: 0,
        ignore_mask: 0,
        state_flags: 0,
        receiver_fields: &[FIELD],
        resumes: &[],
    };
    static VALID: StateBindingDescriptor = BASE;
    static BAD: StateBindingDescriptor = StateBindingDescriptor { receiver_fields: &[BAD_FIELD], ..BASE };
    static MISSING: StateBindingDescriptor =
        StateBindingDescriptor { receiver_fields: &[MISSING_FIELD], ..BASE };

    fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
        Ok(())
    }

    #[test]
    fn script_state_receiver_cache_tracks_layout_catalog_and_owner_lifetime() {
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("state-receiver-cache-{}", std::process::id()));
        fs::create_dir_all(root.join("System")).unwrap();
        fs::write(root.join("System/Default.ini"), "").unwrap();
        fs::write(root.join("System/DefUser.ini"), "").unwrap();
        let owner = CoreOwner::new(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output,
            log_file: None,
        })
        .expect("initialize canonical Core fixture");
        let access = owner.access();
        // SAFETY: the synthetic records are owner-local; metadata is restored before teardown.
        unsafe {
            let class = access.native_class("TextBuffer").unwrap();
            let class_struct = class.cast::<UStruct>();
            let old_children = (*class_struct).children;
            let old_size = (*class_struct).properties_size;
            let property = access
                .construct_object(
                    access.native_class("IntProperty").unwrap(),
                    class.cast(),
                    access.intern_str("CacheField", FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*property).offset = 0;
            (*property).element_size = 4;
            (*property).array_dim = 1;
            (*property).property_flags = 0;
            (*property.cast::<UField>()).next = old_children.cast();
            (*class_struct).children = property.cast();
            (*class_struct).properties_size = old_size.max(8);
            let state_class = access.native_class("State").unwrap();
            let state = access
                .construct_object(
                    state_class,
                    class.cast(),
                    access.intern_str("CacheState", FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UState>();

            access.validate_compiled_state_receiver(state, &VALID).expect("cold inherited layout validation");
            (*property).offset = 4;
            access
                .validate_compiled_state_receiver(state, &VALID)
                .expect("unchanged epochs use successful cache");
            access.invalidate_reflection_caches();
            assert!(
                access.validate_compiled_state_receiver(state, &VALID).is_err(),
                "relink rejects a changed layout"
            );
            (*property).offset = 0;
            access.validate_compiled_state_receiver(state, &VALID).expect("failed validation was not cached");
            assert!(
                access.validate_compiled_state_receiver(state, &BAD).is_err(),
                "descriptor identity is part of the cache key"
            );
            assert!(
                access.validate_compiled_state_receiver(state, &MISSING).is_err(),
                "missing receiver fields are rejected"
            );
            (*property).offset = 4;
            access.install_compiled_states(&[]).unwrap();
            assert!(
                access.validate_compiled_state_receiver(state, &VALID).is_err(),
                "catalog epoch invalidates successful validation"
            );
            (*property).offset = 0;
            access.validate_compiled_state_receiver(state, &VALID).unwrap();

            let index = (*state.cast::<UObject>()).index;
            access.destroy_slot(index).unwrap();
            assert!(
                (&*access.storage()).state_receiver(state.cast()).is_none(),
                "Destroy retires the cached layout"
            );
            access.free_slot(index).unwrap();
            let replacement = access
                .construct_object(
                    state_class,
                    class.cast(),
                    access.intern_str("CacheReplacement", FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UState>();
            assert_eq!((*replacement.cast::<UObject>()).index, index, "exercise a recycled object slot");
            assert!(
                (&*access.storage()).state_receiver(replacement.cast()).is_none(),
                "a recycled slot has no prior owner's cache"
            );
            (*property).offset = 4;
            assert!(
                access.validate_compiled_state_receiver(replacement, &VALID).is_err(),
                "a replacement cannot inherit the old layout"
            );
            (*property).offset = 0;
            access.validate_compiled_state_receiver(replacement, &VALID).unwrap();
            (*class_struct).children = old_children;
            (*property.cast::<UField>()).next = ptr::null_mut();
            let property_index = (*property.cast::<UObject>()).index;
            access.destroy_slot(property_index).unwrap();
            access.free_slot(property_index).unwrap();
            assert!(
                access.validate_compiled_state_receiver(replacement, &VALID).is_err(),
                "unloading a receiver field invalidates the successful layout"
            );
            (*class_struct).properties_size = old_size;
        }
        owner.shutdown().unwrap();
    }
}
