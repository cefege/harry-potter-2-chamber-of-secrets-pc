//! Object loading through `LoadObjectsOps`, package opening and path lookup, and
//! `load_package`.

use super::*;

struct DirectLoadObjects<'a>(CoreAccess<'a>);

impl LoadObjectsOps for DirectLoadObjects<'_> {
    type Error = RuntimeError;
    fn loaded_count(&self) -> RuntimeResult<usize> {
        Ok(unsafe { (*self.0.loader_state()).loaded_objects.len() })
    }
    fn loaded_at(&self, index: usize) -> RuntimeResult<usize> {
        unsafe {
            let loaded = &(*self.0.loader_state()).loaded_objects;
            loaded.get(index).copied()
        }
        .map(|object| object as usize)
        .ok_or_else(|| RuntimeError::new("Loaded object index is out of range"))
    }
    fn current(&self) -> usize {
        unsafe { (*self.0.loader_state()).current_loaded as usize }
    }
    fn set_current(&self, object: usize) {
        unsafe {
            (*self.0.loader_state()).current_loaded = object as *mut UObject;
        }
    }
    fn sort_loaded_from(&self, index: usize) -> RuntimeResult<()> {
        use std::cell::Cell;
        let state = self.0.loader_state();
        let count = unsafe { (*state).loaded_objects.len() } - index;
        // Sorting only reads canonical linker keys; no hook can move this buffer.
        let objects = unsafe { (*state).loaded_objects.as_mut_ptr().add(index) };
        // `compare_loaded_with` chases object -> linker -> export table for every comparison and
        // the sort makes ~15 comparisons per object, repeatedly while preloading grows the list
        // (about 30% of a map load). Read each object's keys once, sort the keys together with
        // their objects using the same quicksort and the same comparison decisions, then write
        // the objects back. Nothing can change an object's linker or export row mid-sort.
        #[derive(Clone, Copy)]
        struct Entry {
            object: *mut UObject,
            linker: usize,
            linker_key: i64,
            offset: Option<i32>,
        }
        let linker_key = |linker: usize| -> RuntimeResult<i64> {
            if linker == 0 {
                Ok(-1)
            } else {
                package_flow::LoadObjectsOps::object_index(self, linker).map(i64::from)
            }
        };
        let mut built = Vec::with_capacity(count);
        for position in 0..count {
            let object = unsafe { *objects.add(position) };
            let address = object as usize;
            let linker = package_flow::LoadObjectsOps::linker(self, address)?;
            let offset = package_flow::LoadObjectsOps::linker_index(self, address)
                .and_then(|row| package_flow::LoadObjectsOps::serial_offset(self, linker, row))
                .ok();
            built.push(Cell::new(Entry { object, linker, linker_key: linker_key(linker)?, offset }));
        }
        let entries = built.as_slice();
        let current = package_flow::LoadObjectsOps::current(self);
        let current_linker = package_flow::LoadObjectsOps::linker(self, current)?;
        let current_offset = std::cell::OnceCell::new();
        let result = crate::sort::quicksort(
            count as isize,
            |valid| if valid { Ok(()) } else { Err(RuntimeError::new("Invalid loaded object sort range")) },
            |a, b| {
                let (ka, kb) = (entries[a as usize].get(), entries[b as usize].get());
                if ka.linker != kb.linker {
                    if ka.linker == current_linker {
                        return Ok(-1);
                    }
                    if kb.linker == current_linker {
                        return Ok(1);
                    }
                    return Ok(if ka.linker_key > kb.linker_key { 1 } else { -1 });
                }
                // An unreadable export row is reported by the original comparison.
                let (Some(ao), Some(bo)) = (ka.offset, kb.offset) else {
                    return package_flow::compare_loaded_with(self, ka.object as usize, kb.object as usize);
                };
                if ka.linker == current_linker {
                    let co = *current_offset.get_or_init(|| {
                        package_flow::LoadObjectsOps::linker_index(self, current)
                            .and_then(|row| {
                                package_flow::LoadObjectsOps::serial_offset(self, current_linker, row)
                            })
                            .ok()
                    });
                    let Some(co) = co else {
                        return package_flow::compare_loaded_with(
                            self,
                            ka.object as usize,
                            kb.object as usize,
                        );
                    };
                    if ao > co && bo < co {
                        return Ok(-1);
                    }
                    if ao < co && bo > co {
                        return Ok(1);
                    }
                }
                Ok(ao.wrapping_sub(bo))
            },
            |a, b| entries[a as usize].swap(&entries[b as usize]),
        );
        // Write back even after an error, exactly as the in-place sort leaves a partial order.
        for (position, entry) in entries.iter().enumerate() {
            unsafe {
                *objects.add(position) = entry.get().object;
            }
        }
        result
    }
    fn needs_load(&self, object: usize) -> RuntimeResult<bool> {
        Ok(unsafe { (*(object as *mut UObject)).object_flags }
            & hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.need_load
            != 0)
    }
    fn preload_object(&self, object: usize) -> RuntimeResult<()> {
        unsafe { preload(self.0, object as *mut UObject) }
    }
    fn postload_object(&self, object: usize) -> RuntimeResult<()> {
        unsafe { self.0.conditional_post_load(object as *mut UObject) }
    }
    fn check_postload_count(&self, original: usize) -> RuntimeResult<()> {
        if self.loaded_count()? != original {
            return Err(RuntimeError::new("PostLoad added objects to the completed preload collection"));
        }
        Ok(())
    }
    fn release_loaded(&self) -> RuntimeResult<()> {
        unsafe {
            (*self.0.loader_state()).loaded_objects.clear();
        }
        Ok(())
    }
    fn linker(&self, object: usize) -> RuntimeResult<usize> {
        Ok(unsafe { (*(object as *mut UObject))._linker as usize })
    }
    fn object_index(&self, object: usize) -> RuntimeResult<i32> {
        Ok(unsafe { (*(object as *mut UObject)).index })
    }
    fn linker_index(&self, object: usize) -> RuntimeResult<i32> {
        Ok(unsafe { (*(object as *mut UObject))._linker_index })
    }
    fn serial_offset(&self, linker: usize, row: i32) -> RuntimeResult<i32> {
        Ok(unsafe { (*export_slot(linker as *mut UObject, row as usize)?).serial_offset })
    }
}

pub(super) fn finish_loading(access: CoreAccess<'_>) -> RuntimeResult<()> {
    let ops = DirectLoadObjects(access);
    package_flow::preload_loaded_with(&ops)?;
    if access.has_compiled_scripts() {
        visit_loaded_linkers(access, |linker, root| access.verify_compiled_catalog_package(linker, root))?;
    }
    package_flow::postload_loaded_with(&ops)?;
    access.flush_localized()?;
    let state = access.loader_state();
    if unsafe { (*state).pending_imports } {
        // EndLoad drops non-native import caches; the export table owns their identity.
        let count = unsafe { (*state).linkers.len() };
        for index in 0..count {
            let linker = unsafe { (&(*state).linkers)[index] };
            if linker.is_null() {
                continue;
            }
            let imports = unsafe { (*linker.cast::<OwnedLinkerLoad>()).raw.base.import_map };
            for row in 0..imports.num.max(0) as usize {
                let slot =
                    unsafe { ptr::addr_of_mut!((*imports.data.cast::<FObjectImport>().add(row)).x_object) };
                let object = unsafe { slot.read_unaligned().cast::<UObject>() };
                if !object.is_null()
                    && unsafe { (*object).object_flags } & crate::object_lifecycle::RF_NATIVE == 0
                {
                    unsafe {
                        slot.write_unaligned(ptr::null_mut());
                    }
                }
            }
        }
        unsafe {
            (*state).pending_imports = false;
        }
    }
    Ok(())
}

/// Opens and parses a package into an owned package value without translating its format.
pub(crate) fn open_package(access: CoreAccess<'_>, path: &Path) -> RuntimeResult<PackageParts> {
    let Some(package) = access.content_profile().and_then(|profile| profile.package_override(path)) else {
        return OwnedPackage::open(path).map(OwnedPackage::into_parts);
    };
    if let Some(parts) = package.prepared.borrow_mut().take() {
        return Ok(parts);
    }
    let canonical = std::fs::canonicalize(&package.path).map_err(|error| {
        RuntimeError::new("Admitted package could not be reopened")
            .with_context(&format!("{}: {error}", package.path.display()))
    })?;
    if canonical != package.path {
        return Err(RuntimeError::new("Admitted package path changed")
            .with_context(&package.path.display().to_string()));
    }
    let parts = OwnedPackage::open(&package.path)?.into_parts();
    let mut context = unsafe { MaybeUninit::<crate::sha256::Sha256Context>::zeroed().assume_init() };
    let mut digest = [0u8; 32];
    // SAFETY: the context and digest are writable, and each byte chunk is live.
    unsafe {
        crate::sha256::init(&mut context);
        for chunk in parts.bytes.chunks(65536) {
            crate::sha256::update(&mut context, chunk.as_ptr(), chunk.len() as u32);
        }
        crate::sha256::final_digest(digest.as_mut_ptr(), &mut context);
    }
    if digest != package.sha256 {
        return Err(RuntimeError::new("Admitted package bytes changed")
            .with_context(&package.path.display().to_string()));
    }
    Ok(parts)
}

pub(crate) fn package_path(access: CoreAccess<'_>, path: &Path) -> RuntimeResult<Option<PathBuf>> {
    let normalized;
    let path = match path.to_str().filter(|text| text.contains('\\')) {
        Some(text) => {
            normalized = PathBuf::from(text.replace('\\', "/"));
            &normalized
        }
        None => path,
    };
    if saved_package_admission::is_saved(path) && path.components().count() > 1 {
        let requested = crate::package_file_owner::system_path(access, path);
        let canonical = std::fs::canonicalize(&requested)
            .map_err(|_| saved_package_admission::unresolved_error(access, &requested))?;
        saved_package_admission::admit_saved(access, &canonical)?;
        return Ok(Some(canonical));
    }
    let requested_save = saved_package_admission::is_saved(path);
    let requested = path;
    let input = crate::native_path::path_to_units(path)?;
    let admitted = access.content_profile().and_then(|profile| profile.package_override(path)).is_some();
    let Some(path) = crate::package_file_owner::find_package_path(access, &input)? else {
        return Ok(None);
    };
    if admitted {
        return Ok(Some(path));
    }
    // One physical package must not acquire two linkers through System/../System
    // search prefixes or an explicitly supplied filename.
    let path = std::fs::canonicalize(&path).map_err(|error| {
        RuntimeError::new("Package filename could not be resolved")
            .with_context(&format!("{}: {error}", path.display()))
    })?;
    if requested_save {
        saved_package_admission::admit_saved(access, &path)?;
    } else {
        saved_package_admission::admit(access, &path)?;
    }
    if saved_package_admission::is_saved(&path) && requested.components().count() > 1 {
        let parent =
            requested.parent().ok_or_else(|| saved_package_admission::unresolved_error(access, requested))?;
        let parent = std::fs::canonicalize(crate::package_file_owner::system_path(access, parent))
            .map_err(|_| saved_package_admission::unresolved_error(access, requested))?;
        if path.parent() != Some(parent.as_path()) {
            return Err(saved_package_admission::unresolved_error(access, requested));
        }
    }
    Ok(Some(path))
}

/// Native and file-backed packages share the source top-level package namespace.
pub(crate) fn find_package_root(access: CoreAccess<'_>, name: i32) -> RuntimeResult<*mut UObject> {
    let class = access.native_class("Package")?;
    Ok(unsafe { access.find_object(class, ptr::null_mut(), name, true) })
}

/// Loads package metadata into canonical Core-owned linker records.
///
/// # Safety
/// Core native classes are initialized and the supplied capability is the engine thread.
pub(crate) unsafe fn load_package(
    access: CoreAccess<'_>,
    path: &Path,
    flags: u32,
) -> RuntimeResult<*mut UObject> {
    unsafe {
        with_load_scope(access, || {
            let linker = get_package_linker_body(access, path, flags, ptr::null_mut(), None)?;
            if flags & hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.verify == 0 {
                let tail = tail_mut_ptr(linker)?;
                if !(*tail).loading {
                    (*tail).loading = true;
                    let count = (*linker.cast::<OwnedLinkerLoad>()).raw.base.export_map.num.max(0);
                    for row in 0..count {
                        if let Err(error) = create_export(access, linker, row as usize) {
                            (*tail_mut_ptr(linker)?).loading = false;
                            return Err(discard_failed_linker(
                                access,
                                linker,
                                error.with_context(&format!("{}: export {row}", path.display())),
                            ));
                        }
                    }
                    (*tail_mut_ptr(linker)?).loading = false;
                }
            }
            Ok(linker)
        })
    }
}
