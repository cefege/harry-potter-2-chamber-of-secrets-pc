//! Lazy array attachment, detachment, archive positions and serialization.

use super::*;

#[derive(Clone, Copy)]
pub(crate) struct LazyArrayBinding {
    pub(crate) linker: *mut UObject,
    pub(crate) row: usize,
    pub(crate) element_width: usize,
    pub(crate) body: crate::lazy_array::LazyArrayBody,
    pub(crate) version: u16,
}

pub(super) fn linker_archive_pointer(linker: *mut UObject) -> *mut c_void {
    unsafe { linker.cast::<u8>().add(ULinkerLoad::FARCHIVE_OFFSET).cast() }
}

pub(super) fn registered_linker(access: CoreAccess<'_>, linker: *mut UObject) -> RuntimeResult<()> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null lazy-array linker"));
    }
    let state = unsafe { &*access.loader_state() };
    if !state.linkers.contains(&linker) {
        return Err(RuntimeError::new("Lazy-array linker is not owned by this Core"));
    }
    Ok(())
}

/// Validates `linker` against this Core's registry, then lends its retained
/// tail to `visit`. The borrow cannot outlive the call.
///
/// `visit` must not load, unload, or run callbacks: those may replace the tail.
pub(super) fn with_registered_tail<R>(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    visit: impl FnOnce(&LoaderTail) -> R,
) -> RuntimeResult<R> {
    registered_linker(access, linker)?;
    // SAFETY: membership establishes an engine-thread-confined owned linker
    // whose initialized tail stays allocated while it remains registered.
    let tail = unsafe { &*tail_ptr(linker)? };
    Ok(visit(tail))
}

pub(crate) fn linker_frozen_package(
    access: CoreAccess<'_>,
    linker: *mut UObject,
) -> RuntimeResult<Option<FrozenPackageId>> {
    registered_linker(access, linker)?;
    // SAFETY: registration establishes the live owned linker on the engine thread.
    Ok(unsafe { (*tail_ptr(linker)?).frozen_package })
}

fn linker_for_archive(access: CoreAccess<'_>, archive: *mut c_void) -> RuntimeResult<*mut UObject> {
    if archive.is_null() {
        return Err(RuntimeError::new("Lazy array has no saved archive"));
    }
    let state = unsafe { &*access.loader_state() };
    for &linker in &state.linkers {
        if !linker.is_null() && linker_archive_pointer(linker) == archive {
            return Ok(linker);
        }
    }
    Err(RuntimeError::new("Saved lazy archive is not owned by this Core"))
}

/// Package bytes, serial start and end, then file version and licensee.
type ExportPayload = (Rc<Vec<u8>>, usize, usize, u16, u16);

fn export_payload(linker: *mut UObject, row: usize) -> RuntimeResult<ExportPayload> {
    let owner = linker.cast::<OwnedLinkerLoad>();
    let tail = unsafe { &*tail_ptr(linker)? };
    let export = tail.exports.get(row).ok_or_else(|| RuntimeError::new("Lazy export index out of range"))?;
    if export.serial_size < 0 || export.serial_offset < 0 {
        return Err(RuntimeError::new("Invalid lazy export serial range"));
    }
    let start =
        usize::try_from(export.serial_offset).map_err(|_| RuntimeError::new("Invalid lazy export offset"))?;
    let size =
        usize::try_from(export.serial_size).map_err(|_| RuntimeError::new("Invalid lazy export size"))?;
    let end = start.checked_add(size).ok_or_else(|| RuntimeError::new("Lazy export range overflow"))?;
    if end > tail.bytes.len() {
        return Err(RuntimeError::new("Lazy export serial range outside package"));
    }
    let version = unsafe { (*owner).raw.base.summary.file_version as u16 };
    let licensee = (unsafe { (*owner).raw.base.summary.file_version as u32 } >> 16) as u16;
    Ok((tail.bytes.clone(), start, end, version, licensee))
}

pub(crate) unsafe fn owner_export_identity(
    access: CoreAccess<'_>,
    object: *mut UObject,
) -> RuntimeResult<(*mut UObject, usize)> {
    if object.is_null() {
        return Err(RuntimeError::new("Cannot attach a lazy array on a null object"));
    }
    let linker = unsafe { ptr::read_unaligned(ptr::addr_of!((*object)._linker)) }.cast::<UObject>();
    let index = unsafe { ptr::read_unaligned(ptr::addr_of!((*object)._linker_index)) };
    if linker.is_null() || index < 0 {
        return Err(RuntimeError::new("Lazy-array owner has no canonical linker export"));
    }
    registered_linker(access, linker)?;
    let row = usize::try_from(index).map_err(|_| RuntimeError::new("Invalid lazy export index"))?;
    let tail = unsafe { &*tail_ptr(linker)? };
    let export =
        tail.exports.get(row).ok_or_else(|| RuntimeError::new("Lazy owner export index out of range"))?;
    if export._object.cast::<UObject>() != object {
        return Err(RuntimeError::new("Lazy-array owner does not match its linker export"));
    }
    Ok((linker, row))
}

fn validate_lazy_archive(
    linker: *mut UObject,
    row: usize,
    archive: &ObjectArchive<'_>,
) -> RuntimeResult<(usize, i32)> {
    if !archive.is_loading() {
        return Err(RuntimeError::new("Lazy attachment requires a loading archive"));
    }
    if archive.is_trans() {
        return Err(RuntimeError::new("Transaction archives do not own lazy linker attachments"));
    }
    if archive.linker_identity() != Some(linker) {
        return Err(RuntimeError::new("Lazy attachment archive uses a different linker mapping"));
    }
    let (bytes, start, end, _, _) = export_payload(linker, row)?;
    let (archive_bytes, range) = archive
        .shared_source_range()
        .ok_or_else(|| RuntimeError::new("Lazy attachment requires shared linker-owned source bytes"))?;
    if !Rc::ptr_eq(&bytes, &archive_bytes) || range.start != start || range.end != end {
        return Err(RuntimeError::new("Lazy attachment source is not the owner's bounded export"));
    }
    let relative = archive.tell()?;
    let absolute = start
        .checked_add(relative)
        .filter(|position| *position <= end)
        .ok_or_else(|| RuntimeError::new("Lazy attachment cursor is outside its export"))?;
    let saved = i32::try_from(absolute).map_err(|_| RuntimeError::new("Lazy saved position exceeds INT"))?;
    if saved <= 0 {
        return Err(RuntimeError::new("Lazy saved position is not a positive package offset"));
    }
    Ok((absolute, saved))
}

fn publish_lazy_list(linker: *mut UObject, tail: &mut LoaderTail) -> RuntimeResult<()> {
    let count = i32::try_from(tail.lazy_loaders.len())
        .map_err(|_| RuntimeError::new("Lazy-loader count exceeds TArray range"))?;
    let capacity = i32::try_from(tail.lazy_loaders.capacity()).unwrap_or(i32::MAX);
    let data = if capacity == 0 { ptr::null_mut() } else { tail.lazy_loaders.as_mut_ptr().cast() };
    unsafe {
        (*linker.cast::<OwnedLinkerLoad>()).raw.lazy_loaders = TArrayRaw { data, num: count, max: capacity };
    }
    Ok(())
}

/// # Safety
/// All object, archive, and descriptor pointers are live for this synchronous attach.
pub(crate) unsafe fn attach_lazy_array(
    access: CoreAccess<'_>,
    object: *mut UObject,
    slots: crate::lazy_array::LazyArraySlots,
    archive: &ObjectArchive<'_>,
    element_width: usize,
    body: crate::lazy_array::LazyArrayBody,
) -> RuntimeResult<()> {
    if element_width == 0 {
        return Err(RuntimeError::new("Lazy-array element width is zero"));
    }
    let (linker, row) = unsafe { owner_export_identity(access, object)? };
    let (position, saved_position) = validate_lazy_archive(linker, row, archive)?;
    let saved_archive = unsafe { ptr::read_unaligned(slots.saved_archive) };
    let current_position = unsafe { ptr::read_unaligned(slots.saved_position) };
    if !saved_archive.is_null() || current_position != 0 {
        return Err(RuntimeError::new("Lazy array is already attached or has stale saved state"));
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    let tail = unsafe { &mut *tail_mut_ptr(linker)? };
    if tail.lazy_loaders.contains(&slots.loader) {
        return Err(RuntimeError::new("Lazy loader is already present in its linker list"));
    }
    if tail.lazy_loaders.len() >= i32::MAX as usize || tail.lazy_entries.len() >= i32::MAX as usize {
        return Err(RuntimeError::new("Lazy-loader count exceeds TArray range"));
    }
    tail.lazy_entries
        .try_reserve(1)
        .map_err(|_| RuntimeError::new("Out of memory growing lazy-array metadata"))?;
    tail.lazy_loaders
        .try_reserve(1)
        .map_err(|_| RuntimeError::new("Out of memory growing lazy-loader list"))?;
    tail.lazy_loaders.push(slots.loader);
    tail.lazy_entries.push(LazyArrayEntry {
        loader: slots.loader,
        array: slots.array,
        saved_archive: slots.saved_archive,
        saved_position: slots.saved_position,
        row,
        element_width,
        body,
    });
    if let Err(error) = publish_lazy_list(linker, tail) {
        tail.lazy_loaders.pop();
        tail.lazy_entries.pop();
        return Err(error);
    }
    tail.archive_position = position;
    let real_archive = unsafe {
        ptr::addr_of_mut!((*owner).raw).cast::<u8>().add(ULinkerLoad::FARCHIVE_OFFSET).cast::<c_void>()
    };
    unsafe {
        ptr::write_unaligned(slots.saved_archive, real_archive);
        ptr::write_unaligned(slots.saved_position, saved_position);
    }
    Ok(())
}

/// Resolves the loader-owned metadata for one still-attached array.
///
/// # Safety
/// The descriptor slots point into a live canonical lazy-array record.
pub(crate) unsafe fn lazy_array_binding(
    access: CoreAccess<'_>,
    slots: crate::lazy_array::LazyArraySlots,
) -> RuntimeResult<Option<LazyArrayBinding>> {
    let saved_archive = unsafe { ptr::read_unaligned(slots.saved_archive) };
    let saved_position = unsafe { ptr::read_unaligned(slots.saved_position) };
    if saved_archive.is_null() {
        if saved_position != 0 {
            return Err(RuntimeError::new("Lazy array has a position without a saved archive"));
        }
        let state = unsafe { &*access.loader_state() };
        for &linker in &state.linkers {
            if linker.is_null() {
                continue;
            }
            let tail = unsafe { &*tail_ptr(linker)? };
            if tail.lazy_loaders.contains(&slots.loader) {
                return Err(RuntimeError::new("Lazy loader is listed without a saved archive"));
            }
        }
        return Ok(None);
    }
    let linker = linker_for_archive(access, saved_archive)?;
    let tail = unsafe { &*tail_ptr(linker)? };
    let entry = tail
        .lazy_entries
        .iter()
        .find(|entry| entry.loader == slots.loader)
        .ok_or_else(|| RuntimeError::new("Saved lazy loader is absent from its linker list"))?;
    if entry.array != slots.array
        || entry.saved_archive != slots.saved_archive
        || entry.saved_position != slots.saved_position
    {
        return Err(RuntimeError::new("Lazy-array descriptor differs from its linker registration"));
    }
    let (_, _, _, version, _) = export_payload(linker, entry.row)?;
    Ok(Some(LazyArrayBinding {
        linker,
        row: entry.row,
        element_width: entry.element_width,
        body: entry.body,
        version,
    }))
}

/// Removes exactly one registered loader and clears its original saved slots.
///
/// # Safety
/// The descriptor slots point into a live canonical lazy-array record.
pub(crate) unsafe fn detach_lazy_array(
    access: CoreAccess<'_>,
    slots: crate::lazy_array::LazyArraySlots,
) -> RuntimeResult<()> {
    let saved_archive = unsafe { ptr::read_unaligned(slots.saved_archive) };
    let saved_position = unsafe { ptr::read_unaligned(slots.saved_position) };
    if saved_archive.is_null() {
        if saved_position != 0 {
            return Err(RuntimeError::new("Lazy array has a position without a saved archive"));
        }
        let state = unsafe { &*access.loader_state() };
        for &linker in &state.linkers {
            if linker.is_null() {
                continue;
            }
            if unsafe { (&*tail_ptr(linker)?).lazy_loaders.contains(&slots.loader) } {
                return Err(RuntimeError::new("Lazy loader is listed without a saved archive"));
            }
        }
        return Ok(());
    }
    let linker = linker_for_archive(access, saved_archive)?;
    let tail = unsafe { &mut *tail_mut_ptr(linker)? };
    let mut found = None;
    for (index, loader) in tail.lazy_loaders.iter().enumerate() {
        if *loader == slots.loader {
            if found.is_some() {
                return Err(RuntimeError::new("Lazy-loader list removal was not unique"));
            }
            found = Some(index);
        }
    }
    let index = found.ok_or_else(|| RuntimeError::new("Lazy-loader list removal was not unique"))?;
    let entry = tail
        .lazy_entries
        .get(index)
        .ok_or_else(|| RuntimeError::new("Lazy-loader metadata list is inconsistent"))?;
    if entry.array != slots.array
        || entry.saved_archive != slots.saved_archive
        || entry.saved_position != slots.saved_position
    {
        return Err(RuntimeError::new("Lazy-array descriptor differs from its linker registration"));
    }
    tail.lazy_loaders.remove(index);
    tail.lazy_entries.remove(index);
    if tail.lazy_loaders.is_empty() {
        tail.lazy_loaders = Vec::new();
        tail.lazy_entries = Vec::new();
    }
    publish_lazy_list(linker, tail)?;
    unsafe {
        ptr::write_unaligned(slots.saved_archive, ptr::null_mut());
        ptr::write_unaligned(slots.saved_position, 0);
    }
    let _ = saved_position;
    Ok(())
}

pub(super) unsafe fn clear_lazy_loader_fields(loader: *mut c_void) -> RuntimeResult<()> {
    if loader.is_null() {
        return Err(RuntimeError::new("Null lazy-loader identity during final detach"));
    }
    let loader = loader.cast::<FLazyLoader>();
    unsafe {
        ptr::write_unaligned(ptr::addr_of_mut!((*loader).saved_ar), ptr::null_mut());
        ptr::write_unaligned(ptr::addr_of_mut!((*loader).saved_pos), 0);
    }
    Ok(())
}

/// Returns the shared linker file cursor, which may be in another export.
pub(crate) unsafe fn lazy_archive_position(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    row: usize,
) -> RuntimeResult<usize> {
    registered_linker(access, linker)?;
    let tail = unsafe { &*tail_ptr(linker)? };
    if row >= tail.exports.len() {
        return Err(RuntimeError::new("Lazy source export index out of range"));
    }
    if tail.archive_position > tail.bytes.len() {
        return Err(RuntimeError::new("Lazy linker cursor outside package"));
    }
    Ok(tail.archive_position)
}

/// Sets the shared file cursor. Deferred body reads remain export-bounded in
/// `serialize_lazy_array_source`; restoring another export's cursor is valid.
pub(crate) unsafe fn set_lazy_archive_position(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    row: usize,
    position: usize,
) -> RuntimeResult<()> {
    registered_linker(access, linker)?;
    let tail = unsafe { &mut *tail_mut_ptr(linker)? };
    if row >= tail.exports.len() {
        return Err(RuntimeError::new("Lazy source export index out of range"));
    }
    if position > tail.bytes.len() {
        return Err(RuntimeError::new("Lazy seek outside package"));
    }
    tail.archive_position = position;
    Ok(())
}

/// Serializes one deferred body directly from its shared bounded linker export.
///
/// # Safety
/// The linker and array remain live through the typed body call; the callback
/// must not retain the temporary archive or source borrow.
pub(crate) unsafe fn serialize_lazy_array_source(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    row: usize,
    position: usize,
    array: *mut c_void,
    body: crate::lazy_array::LazyArrayBody,
) -> RuntimeResult<()> {
    registered_linker(access, linker)?;
    let (bytes, start, end, version, licensee) = export_payload(linker, row)?;
    if position < start || position > end {
        return Err(RuntimeError::new("Lazy saved position is outside its export"));
    }
    let payload = crate::package_archive::ExportArchive::from_shared_range(bytes, start..end)?;
    let mapping = LinkerMapping { access, linker };
    let archive = ObjectArchive::loading(payload, ArchiveFlags::new(version, licensee, true), &mapping);
    archive.seek(position - start)?;
    let result = unsafe { body(access, array, &archive) };
    let cursor = archive.tell().and_then(|relative| {
        start.checked_add(relative).ok_or_else(|| RuntimeError::new("Lazy archive position overflow"))
    });
    if let Ok(cursor) = cursor
        && registered_linker(access, linker).is_ok()
    {
        unsafe {
            (&mut *tail_mut_ptr(linker)?).archive_position = cursor;
        }
    }
    match result {
        Err(error) => Err(error),
        Ok(()) => {
            let cursor = cursor?;
            unsafe {
                set_lazy_archive_position(access, linker, row, cursor)?;
            }
            Ok(())
        }
    }
}
