//! Preload, loader serialization and destruction, `ResetLoaders`/`SetLinker`
//! operations, and loaded-linker traversal.

use super::*;

/// Resolves one object export without retaining a table borrow through construction callbacks.
///
/// # Safety
/// `object` is a live canonical object with valid linker and export identity.
pub(crate) unsafe fn preload(access: CoreAccess<'_>, object: *mut UObject) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Cannot preload a null object"));
    }
    let constants = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
    let mut flags = unsafe { (*object).object_flags };
    if flags & constants.need_load == 0 || flags & constants.preloading != 0 {
        return Ok(());
    }
    let structure = access.native_class("Struct")?;
    if unsafe { crate::object_model::is_a(object.cast(), structure.cast()) } {
        let superclass =
            unsafe { (*object.cast::<hp2_abi::engine::generated::UField>()).super_field.cast::<UObject>() };
        if !superclass.is_null() {
            unsafe {
                preload(access, superclass)?;
            }
        }
    }
    flags = unsafe { (*object).object_flags };
    if flags & constants.need_load == 0 || flags & constants.preloading != 0 {
        return Ok(());
    }
    let linker = unsafe { (*object)._linker.cast::<UObject>() };
    if linker.is_null() {
        return Err(RuntimeError::new("Object requiring load has no linker"));
    }
    let object_name = native_name_for(&access.name_text(i32::from_ne_bytes(unsafe { (*object).name }))?);
    let path = unsafe { (&*tail_ptr(linker)?).path.clone() };
    let context = format!(
        "{}: {object_name}",
        path.as_deref().map(Path::display).map(|v| v.to_string()).unwrap_or_default()
    );
    unsafe {
        (*object).object_flags = (flags & !constants.need_load) | constants.preloading;
    }
    let result =
        unsafe { preload_body(access, linker, object) }.map_err(|error| error.with_context(&context));
    if result.is_ok() {
        unsafe {
            (*object).object_flags &= !constants.preloading;
        }
    }
    result
}

unsafe fn preload_body(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    object: *mut UObject,
) -> RuntimeResult<()> {
    let row = unsafe { (*object)._linker_index };
    if row < 0 {
        return Err(RuntimeError::new("Invalid export index during preload"));
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    let (bytes, serial_size, serial_offset, version, licensee) = unsafe {
        let tail = { &*tail_ptr(linker)? };
        let row = usize::try_from(row)
            .map_err(|_| RuntimeError::new("Export index out of range during preload"))?;
        let export = *tail
            .exports
            .get(row)
            .ok_or_else(|| RuntimeError::new("Export index out of range during preload"))?;
        (
            tail.bytes.clone(),
            export.serial_size,
            export.serial_offset,
            (*owner).raw.base.summary.file_version as u16,
            ((*owner).raw.base.summary.file_version as u32 >> 16) as u16,
        )
    };
    if serial_size < 0 || serial_offset < 0 {
        return Err(RuntimeError::new("Invalid export serial range"));
    }
    let export = crate::package_archive::PackageExport {
        class_index: 0,
        super_index: 0,
        package_index: 0,
        object_name: 0,
        object_flags: 0,
        serial_size,
        serial_offset,
        offset: 0,
        end_offset: 0,
    };
    // The cursor validates both the seek and the end bound against source bytes.
    let payload = crate::package_archive::shared_export_archive(bytes, &export)?;
    let mapping = LinkerMapping { access, linker };
    let archive = ObjectArchive::loading(payload, ArchiveFlags::new(version, licensee, true), &mapping);
    unsafe {
        access.serialize_object(object, &archive)?;
    }
    let consumed = archive.tell()?;
    if consumed != serial_size as usize {
        return Err(RuntimeError::new("Export serial size mismatch")
            .with_context(&format!("{consumed}/{}", serial_size)));
    }
    let row =
        usize::try_from(row).map_err(|_| RuntimeError::new("Export index out of range during preload"))?;
    let absolute_position = usize::try_from(serial_offset)
        .map_err(|_| RuntimeError::new("Invalid export serial offset"))?
        .checked_add(consumed)
        .ok_or_else(|| RuntimeError::new("Lazy linker cursor overflow"))?;
    unsafe {
        set_lazy_archive_position(access, linker, row, absolute_position)?;
    }
    Ok(())
}

/// Serializes the native prefix fields without duplicating their object/name maps.
///
/// # Safety
/// `linker` is a live canonical LinkerLoad object and the archive mapping is valid.
pub(crate) unsafe fn loader_serialize(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    archive: &ObjectArchive<'_>,
) -> RuntimeResult<()> {
    let owner = linker.cast::<OwnedLinkerLoad>();
    let (name_map, import_map, export_map) =
        unsafe { ((*owner).raw.base.name_map, (*owner).raw.base.import_map, (*owner).raw.base.export_map) };
    for (map, size) in [
        (import_map, std::mem::size_of::<FObjectImport>()),
        (export_map, std::mem::size_of::<FObjectExport>()),
    ] {
        let count =
            usize::try_from(map.num.max(0)).map_err(|_| RuntimeError::new("Negative linker table count"))?;
        let bytes =
            count.checked_mul(size).ok_or_else(|| RuntimeError::new("Linker table byte count overflow"))?;
        archive.count_bytes(bytes, bytes)?;
    }
    for row in 0..name_map.num.max(0) as usize {
        let slot = unsafe { ptr::addr_of_mut!((*name_map.data.cast::<FName>().add(row)).index) };
        unsafe {
            archive.serialize_name_slot(slot)?;
        }
    }
    unsafe {
        archive.serialize_object_slot(ptr::addr_of_mut!((*owner).raw.base.linker_root).cast())?;
    }
    for row in 0..export_map.num.max(0) as usize {
        let export = unsafe { export_map.data.cast::<FObjectExport>().add(row) };
        let name = unsafe { ptr::addr_of_mut!((*export).object_name).cast::<i32>() };
        unsafe {
            archive.serialize_name_slot(name)?;
        }
    }
    for row in 0..import_map.num.max(0) as usize {
        let import = unsafe { import_map.data.cast::<FObjectImport>().add(row) };
        unsafe {
            archive.serialize_object_slot(ptr::addr_of_mut!((*import).source_linker).cast())?;
            archive.serialize_name_slot(ptr::addr_of_mut!((*import).class_package).cast())?;
            archive.serialize_name_slot(ptr::addr_of_mut!((*import).class_name).cast())?;
        }
    }
    let _ = access;
    Ok(())
}

/// Tears down direct Rust-owned LinkerLoad state before releasing its owned tail.
///
/// # Safety
/// `linker` is a live owned LinkerLoad allocation already in its teardown phase.
pub(crate) unsafe fn loader_destroy(access: CoreAccess<'_>, linker: *mut UObject) -> RuntimeResult<()> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null LinkerLoad allocation"));
    }
    let mut ops = CoreDestroyLoadOps { access };
    let policy = crate::linker_runtime::destroy_load_direct_with(&mut ops, linker as usize);
    let owner = linker.cast::<OwnedLinkerLoad>();
    let (still_registered, tail_release_safe) = unsafe {
        let linkers = &(*access.loader_state()).linkers;
        (linkers.contains(&linker), !(*owner).initialized || (*owner).tail_release_safe)
    };
    if still_registered || !tail_release_safe {
        let message = if still_registered {
            "Linker tail retained because the linker remains registered"
        } else {
            "Linker tail retained because export detachment was not verified"
        };
        return match policy {
            Err(error) => Err(error.with_context(message)),
            Ok(()) => Err(RuntimeError::new(message)),
        };
    }
    let tail = unsafe { destroy_tail(linker) };
    policy.and(tail)
}

struct CoreDestroyLoadOps<'a> {
    access: CoreAccess<'a>,
}

impl package_flow::ResetLoadersOps for CoreDestroyLoadOps<'_> {
    type Error = RuntimeError;
    fn loader_count(&self) -> RuntimeResult<i32> {
        i32::try_from(unsafe { (*self.access.loader_state()).linkers.len() })
            .map_err(|_| RuntimeError::new("Core loader count exceeds INT"))
    }
    fn loader_at(&self, index: i32) -> RuntimeResult<usize> {
        unsafe { &(*self.access.loader_state()).linkers }
            .get(index as usize)
            .copied()
            .map(|linker| linker as usize)
            .ok_or_else(|| RuntimeError::new("Core loader index is out of range"))
    }
    fn loader_root(&self, linker: usize) -> RuntimeResult<usize> {
        Ok(unsafe { (*(linker as *mut OwnedLinkerLoad)).raw.base.linker_root } as usize)
    }
    fn export_count(&self, linker: usize) -> RuntimeResult<usize> {
        let mut ops = CoreDestroyLoadOps { access: self.access };
        let count = crate::linker_runtime::DestroyLoadOps::export_count(&mut ops, linker)?;
        usize::try_from(count).map_err(|_| RuntimeError::new("Negative linker export count"))
    }
    fn export_object(&self, linker: usize, index: usize) -> RuntimeResult<usize> {
        let mut ops = CoreDestroyLoadOps { access: self.access };
        crate::linker_runtime::DestroyLoadOps::export_object(&mut ops, linker, index as i32)
    }
    fn object_class_flags(&self, object: usize) -> RuntimeResult<usize> {
        let class = unsafe { (*(object as *mut UObject)).class.cast::<UClass>() };
        Ok(unsafe { (*class).class_flags } as usize)
    }
    fn detach_export(&self, linker: usize, index: usize) -> RuntimeResult<()> {
        let mut ops = CoreDestroyLoadOps { access: self.access };
        crate::linker_runtime::DestroyLoadOps::detach_export(&mut ops, linker, index as i32)
    }
    fn detach_lazy(&self, linker: usize) -> RuntimeResult<()> {
        let mut ops = CoreDestroyLoadOps { access: self.access };
        crate::linker_runtime::DestroyLoadOps::detach_all_lazy(&mut ops, linker)
    }
    fn delete_loader(&self, linker: usize) -> RuntimeResult<()> {
        unsafe { self.access.delete_object(linker as *mut UObject) }
    }
}

impl crate::linker_runtime::DestroyLoadOps for CoreDestroyLoadOps<'_> {
    type Error = RuntimeError;

    fn unloading_log(&mut self, linker: usize) -> RuntimeResult<()> {
        let linker = linker as *mut UObject;
        let owner = linker.cast::<OwnedLinkerLoad>();
        let root = unsafe {
            let root = (*owner).raw.base.linker_root.cast::<UObject>();
            if root.is_null() { (*linker).outer.cast::<UObject>() } else { root }
        };
        if root.is_null() {
            return Err(RuntimeError::new("LinkerLoad has no package root"));
        }
        let root_name = self.access.name_text(i32::from_ne_bytes(unsafe { (*root).name }))?;
        let class = unsafe { (*root).class.cast::<UObject>() };
        if class.is_null() {
            return Err(RuntimeError::new("LinkerLoad package root has no class"));
        }
        let class_name = self.access.name_text(i32::from_ne_bytes(unsafe { (*class).name }))?;
        let mut message = "Unloading: ".chars().map(u32::from).collect::<Vec<_>>();
        message.extend(class_name);
        message.push(u32::from(' '));
        message.extend(root_name);
        let category = self.access.intern_str("Log", crate::name_owner::FindName::Add)?;
        self.access.emit_log(category, &message)
    }

    fn detach_all_lazy(&mut self, linker: usize) -> RuntimeResult<()> {
        let linker = linker as *mut UObject;
        let mut first_error = registered_linker(self.access, linker).err();
        let mut allow_load = first_error.is_none();
        let mut index = 0;
        loop {
            // Keep the native list published until bulk detachment completes.
            // Copy each descriptor before callbacks, which may change the list.
            let (entry, loader, header_consistent) = unsafe {
                let owner = linker.cast::<OwnedLinkerLoad>();
                let tail = &*tail_ptr(linker)?;
                let header = (*owner).raw.lazy_loaders;
                let count = i32::try_from(tail.lazy_loaders.len()).unwrap_or(i32::MAX);
                let capacity = i32::try_from(tail.lazy_loaders.capacity()).unwrap_or(i32::MAX);
                let data =
                    if capacity == 0 { ptr::null_mut() } else { tail.lazy_loaders.as_ptr() as *mut c_void };
                (
                    tail.lazy_entries.get(index).copied(),
                    tail.lazy_loaders.get(index).copied(),
                    tail.lazy_loaders.len() == tail.lazy_entries.len()
                        && header.num == count
                        && header.max == capacity
                        && header.data.cast::<c_void>() == data,
                )
            };
            if !header_consistent {
                if first_error.is_none() {
                    first_error =
                        Some(RuntimeError::new("Linker lazy-loader header differs from its owned list"));
                }
                allow_load = false;
            }
            let Some(entry) = entry else {
                let Some(loader) = loader else {
                    break;
                };
                if first_error.is_none() {
                    first_error = Some(RuntimeError::new("Lazy-loader list has an unregistered identity"));
                }
                if let Err(error) = unsafe { clear_lazy_loader_fields(loader) }
                    && first_error.is_none()
                {
                    first_error = Some(error);
                }
                index += 1;
                continue;
            };
            let valid_saved_slots = !entry.saved_archive.is_null() && !entry.saved_position.is_null();
            let saved_archive = if valid_saved_slots {
                unsafe { ptr::read_unaligned(entry.saved_archive) }
            } else {
                ptr::null_mut()
            };
            if loader != Some(entry.loader)
                || !valid_saved_slots
                || saved_archive != linker_archive_pointer(linker)
            {
                if first_error.is_none() {
                    first_error = Some(RuntimeError::new(
                        "Lazy-loader registration has inconsistent identity or saved slots",
                    ));
                }
                allow_load = false;
            }
            if allow_load && unsafe { ptr::read_unaligned(entry.saved_position) } > 0 {
                let slots = crate::lazy_array::LazyArraySlots {
                    array: entry.array,
                    loader: entry.loader,
                    saved_archive: entry.saved_archive,
                    saved_position: entry.saved_position,
                };
                if let Err(error) = unsafe { crate::lazy_array::lazy_array_load(self.access, slots) } {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    allow_load = false;
                }
            }
            // A callback may already have detached this entry. Do not skip the
            // replacement at this index, or touch an entry after its removal.
            let still_current = unsafe {
                (&*tail_ptr(linker)?)
                    .lazy_entries
                    .get(index)
                    .is_some_and(|current| current.loader == entry.loader)
            };
            if !still_current {
                continue;
            }
            if valid_saved_slots {
                unsafe {
                    ptr::write_unaligned(entry.saved_archive, ptr::null_mut());
                    ptr::write_unaligned(entry.saved_position, 0);
                }
            } else if let Err(error) = unsafe { clear_lazy_loader_fields(entry.loader) }
                && first_error.is_none()
            {
                first_error = Some(error);
            }
            if let Some(loader) = loader.filter(|loader| *loader != entry.loader)
                && let Err(error) = unsafe { clear_lazy_loader_fields(loader) }
                && first_error.is_none()
            {
                first_error = Some(error);
            }
            index += 1;
        }
        unsafe {
            // Completed prefixes may already have been destroyed reentrantly.
            // Releasing pointer lists must not dereference their entries again.
            (*linker.cast::<OwnedLinkerLoad>()).raw.lazy_loaders =
                TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            let tail = &mut *tail_mut_ptr(linker)?;
            tail.lazy_loaders = Vec::new();
            tail.lazy_entries = Vec::new();
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn export_count(&mut self, linker: usize) -> RuntimeResult<i32> {
        Ok(unsafe { (*(linker as *mut OwnedLinkerLoad)).raw.base.export_map.num })
    }

    fn export_object(&mut self, linker: usize, index: i32) -> RuntimeResult<usize> {
        let owner = linker as *mut OwnedLinkerLoad;
        let map = unsafe { (*owner).raw.base.export_map };
        let row =
            usize::try_from(index).map_err(|_| RuntimeError::new("Linker export index is out of range"))?;
        if row >= map.num.max(0) as usize || map.data.is_null() {
            return Err(RuntimeError::new("Linker export index is out of range"));
        }
        let export = unsafe { map.data.cast::<FObjectExport>().add(row) };
        Ok(unsafe { ptr::read_unaligned(ptr::addr_of!((*export)._object)) } as usize)
    }

    fn detach_export(&mut self, linker: usize, index: i32) -> RuntimeResult<()> {
        let linker = linker as *mut UObject;
        let object = self.export_object(linker as usize, index)? as *mut UObject;
        if object.is_null() {
            return Ok(());
        }
        let object_linker = unsafe { ptr::read_unaligned(ptr::addr_of!((*object)._linker)) };
        let object_index = unsafe { ptr::read_unaligned(ptr::addr_of!((*object)._linker_index)) };
        if object_linker.cast::<UObject>() != linker || object_index != index {
            return Err(RuntimeError::new("Linker export has an inconsistent object identity"));
        }
        unsafe {
            self.access.unlink_object(object)?;
        }
        Ok(())
    }

    fn finish_export_detachment(&mut self, linker: usize) -> RuntimeResult<()> {
        let linker = linker as *mut UObject;
        for index in 0..self.access.object_count() {
            let object = self.access.object_at(index);
            if object.is_null() || object == linker {
                continue;
            }
            let object_linker =
                unsafe { ptr::read_unaligned(ptr::addr_of!((*object)._linker)).cast::<UObject>() };
            if object_linker == linker {
                return Err(RuntimeError::new("Linker export remains attached")
                    .with_context(&format!("object slot {index}")));
            }
        }

        let owner = linker.cast::<OwnedLinkerLoad>();
        let (lazy, loader, alt_loader) =
            unsafe { ((*owner).raw.lazy_loaders, (*owner).raw.loader, (*owner).raw.alt_loader) };
        if lazy.num != 0 || !lazy.data.is_null() {
            return Err(RuntimeError::new("Linker lazy loaders remain attached"));
        }
        if !loader.is_null() || !alt_loader.is_null() {
            return Err(RuntimeError::new("Linker archive handles remain attached"));
        }
        let exports = unsafe { (*owner).raw.base.export_map };
        if exports.num < 0 {
            return Err(RuntimeError::new("Negative linker export count"));
        }
        if exports.num > 0 && exports.data.is_null() {
            return Err(RuntimeError::new("Linker export table has no backing storage"));
        }
        for row in 0..exports.num as usize {
            let export = unsafe { exports.data.cast::<FObjectExport>().add(row) };
            let object = unsafe { ptr::read_unaligned(ptr::addr_of!((*export)._object)) };
            if !object.is_null() {
                return Err(RuntimeError::new("Linker export remains attached")
                    .with_context(&format!("export {row}")));
            }
        }
        unsafe {
            (*owner).tail_release_safe = true;
        }
        Ok(())
    }

    fn unregister(&mut self, linker: usize) -> RuntimeResult<()> {
        let state = unsafe { &mut *self.access.loader_state() };
        state.forget_frozen_linker(linker as *mut UObject);
        state.linkers.retain(|entry| *entry != linker as *mut UObject);
        Ok(())
    }

    fn archive(
        &mut self,
        linker: usize,
        field: crate::linker_runtime::DestroyLoadArchive,
    ) -> RuntimeResult<usize> {
        let owner = linker as *mut OwnedLinkerLoad;
        let archive = unsafe {
            match field {
                crate::linker_runtime::DestroyLoadArchive::Loader => (*owner).raw.loader,
                crate::linker_runtime::DestroyLoadArchive::AltLoader => (*owner).raw.alt_loader,
            }
        };
        if archive.is_null() {
            Ok(0)
        } else {
            Err(RuntimeError::new("LinkerLoad contains an unowned archive handle"))
        }
    }

    fn close_archive(&mut self, _archive: usize) -> RuntimeResult<()> {
        // There is no standalone archive allocation on the Rust-owned load path.
        Ok(())
    }

    fn clear_archive(
        &mut self,
        linker: usize,
        field: crate::linker_runtime::DestroyLoadArchive,
    ) -> RuntimeResult<()> {
        let owner = linker as *mut OwnedLinkerLoad;
        unsafe {
            match field {
                crate::linker_runtime::DestroyLoadArchive::Loader => (*owner).raw.loader = ptr::null_mut(),
                crate::linker_runtime::DestroyLoadArchive::AltLoader => {
                    (*owner).raw.alt_loader = ptr::null_mut()
                }
            }
        }
        Ok(())
    }

    fn super_destroy(&mut self, _linker: usize) -> RuntimeResult<()> {
        // The owner lifecycle dispatcher runs Rust UObject destruction immediately after this policy.
        Ok(())
    }
}

struct CoreSetLinkerOps;

impl crate::linker_runtime::SetLinkerOps for CoreSetLinkerOps {
    type Error = RuntimeError;

    fn current_linker(&mut self, object: usize) -> RuntimeResult<usize> {
        // SAFETY: this adapter is only used with live canonical Core objects.
        let object = object as *mut UObject;
        Ok(unsafe { ptr::read_unaligned(ptr::addr_of!((*object)._linker)) } as usize)
    }

    fn current_index(&mut self, object: usize) -> RuntimeResult<i32> {
        // SAFETY: this adapter is only used with live canonical Core objects.
        let object = object as *mut UObject;
        Ok(unsafe { ptr::read_unaligned(ptr::addr_of!((*object)._linker_index)) })
    }

    fn export_object(&mut self, linker: usize, index: i32) -> RuntimeResult<usize> {
        let linker = linker as *mut UObject;
        let row = usize::try_from(index)
            .map_err(|_| RuntimeError::new("Object has an invalid linker export index"))?;
        // SAFETY: `linker` is the object's previously stored canonical linker.
        let map = unsafe { (*linker.cast::<OwnedLinkerLoad>()).raw.base.export_map };
        if row >= map.num.max(0) as usize || map.data.is_null() {
            return Err(RuntimeError::new("Object linker export index is out of range"));
        }
        // SAFETY: the checked map row is live for the duration of this engine-thread operation.
        let export = unsafe { map.data.cast::<FObjectExport>().add(row) };
        Ok(unsafe { ptr::read_unaligned(ptr::addr_of!((*export)._object)) } as usize)
    }

    fn set_export_object(&mut self, linker: usize, index: i32, object: usize) -> RuntimeResult<()> {
        let linker = linker as *mut UObject;
        let row = usize::try_from(index)
            .map_err(|_| RuntimeError::new("Object has an invalid linker export index"))?;
        // SAFETY: `linker` is the object's previously stored canonical linker.
        let map = unsafe { (*linker.cast::<OwnedLinkerLoad>()).raw.base.export_map };
        if row >= map.num.max(0) as usize || map.data.is_null() {
            return Err(RuntimeError::new("Object linker export index is out of range"));
        }
        // SAFETY: the checked map row is live for the duration of this engine-thread operation.
        let export = unsafe { map.data.cast::<FObjectExport>().add(row) };
        // SAFETY: the export row is canonical and `object` is the already-validated owner.
        unsafe {
            ptr::write_unaligned(ptr::addr_of_mut!((*export)._object), (object as *mut UObject).cast());
        }
        Ok(())
    }

    fn set_object_linker(&mut self, object: usize, linker: usize) -> RuntimeResult<()> {
        let object = object as *mut UObject;
        // SAFETY: the generic SetLinker kernel receives live canonical object/linker handles.
        unsafe {
            ptr::write_unaligned(ptr::addr_of_mut!((*object)._linker), (linker as *mut UObject).cast());
        }
        Ok(())
    }

    fn set_object_index(&mut self, object: usize, index: i32) -> RuntimeResult<()> {
        let object = object as *mut UObject;
        // SAFETY: the generic SetLinker kernel receives a live canonical object handle.
        unsafe { ptr::write_unaligned(ptr::addr_of_mut!((*object)._linker_index), index) };
        Ok(())
    }
    fn invalid_export_owner(&mut self, _object: usize, _linker: usize, _index: i32) -> RuntimeError {
        RuntimeError::new("Object linker export does not own the object")
    }
}

impl CoreAccess<'_> {
    /// Returns the cached digest of the exact bytes retained by a live linker.
    ///
    /// No disk read occurs; a replaced file cannot change this loaded identity.
    ///
    /// # Errors
    /// Rejects null, foreign, detached, or uninitialized linkers.
    pub fn linker_package_sha256(self, linker: *mut UObject) -> RuntimeResult<[u8; 32]> {
        // No callback or mutation occurs while the tail is borrowed.
        with_registered_tail(self, linker, |tail| {
            *tail.sha256.get_or_init(|| {
                let mut digest = [0u8; 32];
                // SAFETY: the hash context has only integer fields, all-zero is a
                // valid initial value, and init establishes the SHA-256 state.
                unsafe {
                    let mut context = MaybeUninit::<crate::sha256::Sha256Context>::zeroed().assume_init();
                    crate::sha256::init(&raw mut context);
                    for chunk in tail.bytes.chunks(u32::MAX as usize) {
                        crate::sha256::update(&raw mut context, chunk.as_ptr(), chunk.len() as u32);
                    }
                    crate::sha256::final_digest(digest.as_mut_ptr(), &raw mut context);
                }
                digest
            })
        })
    }

    /// Copies the original source path retained by a live canonical linker.
    ///
    /// # Errors
    /// Rejects foreign/uninitialized linkers or packages without a disk source.
    pub fn linker_package_path(self, linker: *mut UObject) -> RuntimeResult<PathBuf> {
        // The validated tail is borrowed without loading or callbacks.
        with_registered_tail(self, linker, |tail| tail.path.clone())?
            .ok_or_else(|| RuntimeError::new("Loaded package has no source path"))
    }

    /// Loads every context-eligible export in a package, retaining its cached linker.
    ///
    /// `verify` suppresses the explicit LoadAllObjects phase, as in native
    /// LoadPackage. Import verification and selected-object materialization are
    /// separate operations.
    ///
    /// # Safety
    /// Bootstrap is complete, and every type actually constructed has a complete
    /// compatible Rust declaration. This capability is used on the engine thread.
    pub unsafe fn load_package(self, path: &Path, flags: u32) -> RuntimeResult<*mut UObject> {
        unsafe { load_package(self, path, flags) }
    }

    /// Acquires a linker without constructing unrelated exports, checking an optional GUID.
    ///
    /// # Safety
    /// Bootstrap is complete; `parent` is null or a live package and every constructed
    /// class has a complete compatible Rust record declaration.
    pub unsafe fn get_package_linker(
        self,
        path: &Path,
        flags: u32,
        parent: *mut UObject,
        expected_guid: Option<&[u32; 4]>,
    ) -> RuntimeResult<*mut UObject> {
        unsafe { get_package_linker(self, path, flags, parent, expected_guid) }
    }
    /// Verifies every import of a canonical linker in source order.
    ///
    /// # Safety
    /// `linker` is a live, registered Core-owned `ULinkerLoad`.
    pub unsafe fn verify_linker(self, linker: *mut UObject) -> RuntimeResult<()> {
        if linker.is_null() {
            return Err(RuntimeError::new("Cannot verify a null linker"));
        }
        let owner = linker.cast::<OwnedLinkerLoad>();
        if unsafe { !(*owner).initialized || (*owner).raw.base.success == 0 } {
            return Err(RuntimeError::new("Cannot verify an uninitialized linker"));
        }
        verify_linker_imports(self, linker)
    }

    /// `UObject::ResetLoaders(outer, DynamicOnly, ForceLazyLoad)` over canonical linkers.
    ///
    /// # Safety
    /// `outer` is null or a live canonical package, and all package-owned objects remain
    /// valid on the engine thread for the duration of the synchronous reset.
    pub unsafe fn reset_loaders(
        self,
        outer: *mut UObject,
        dynamic_only: bool,
        force_lazy_load: bool,
    ) -> RuntimeResult<()> {
        package_flow::reset_loaders_with(
            &CoreDestroyLoadOps { access: self },
            outer as usize,
            dynamic_only,
            force_lazy_load,
            hp2_abi::engine::generated::CLASS_RUNTIME_STATIC as usize,
        )
    }

    /// Preloads one linked object, preserving recursive-load and error ordering.
    ///
    /// # Safety
    /// `object` is a live canonical object with valid linker and export identity.
    pub unsafe fn preload(self, object: *mut UObject) -> RuntimeResult<()> {
        unsafe { preload(self, object) }
    }
    /// Detaches an object from its canonical export and clears its linker identity.
    ///
    /// # Safety
    /// `object` must be a live Rust-owned object on this engine thread.
    pub(crate) unsafe fn unlink_object(self, object: *mut UObject) -> RuntimeResult<()> {
        if object.is_null() {
            return Err(RuntimeError::new("Cannot unlink a null object"));
        }
        let _ = self;
        let mut ops = CoreSetLinkerOps;
        crate::linker_runtime::set_linker_with(&mut ops, object as usize, 0, -1)
    }
}

/// Copies each identity before callbacks; no borrow of the growable linker table escapes.
pub(crate) fn visit_loaded_linkers(
    access: CoreAccess<'_>,
    mut visit: impl FnMut(*mut UObject, *mut UObject) -> RuntimeResult<()>,
) -> RuntimeResult<()> {
    let mut index = 0;
    loop {
        let linker = unsafe {
            let linkers = &(*access.loader_state()).linkers;
            linkers.get(index).copied()
        };
        let Some(linker) = linker else {
            break;
        };
        index += 1;
        if linker.is_null() {
            continue;
        }
        registered_linker(access, linker)?;
        let root = unsafe { (*linker.cast::<OwnedLinkerLoad>()).raw.base.linker_root.cast::<UObject>() };
        visit(linker, root)?;
    }
    Ok(())
}
