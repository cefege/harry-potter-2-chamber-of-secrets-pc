//! Package roots and linker flags, export naming, export creation and the linker
//! archive mapping.

use super::*;

pub(crate) fn native_name_for(text: &[u32]) -> String {
    text.iter().filter_map(|unit| char::from_u32(*unit)).collect()
}
pub(crate) fn linker_for_root(access: CoreAccess<'_>, root: *mut UObject) -> Option<*mut UObject> {
    let count = unsafe { (*access.loader_state()).linkers.len() };
    for index in 0..count {
        let linker = unsafe { (&(*access.loader_state()).linkers)[index] };
        if linker.is_null() {
            continue;
        }
        let owner = linker.cast::<OwnedLinkerLoad>();
        if unsafe { (*owner).initialized && (*owner).raw.base.linker_root.cast::<UObject>() == root }
            && unsafe { (*owner).raw.base.success != 0 || (*(*owner).tail.as_ptr()).loading }
        {
            return Some(linker);
        }
    }
    None
}

pub(super) fn package_root_and_linker(
    access: CoreAccess<'_>,
    name: &[u32],
) -> RuntimeResult<(*mut UObject, *mut UObject)> {
    package_root_and_linker_flags(access, name, hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.no_verify)
}

pub(crate) fn package_root_and_linker_flags(
    access: CoreAccess<'_>,
    name: &[u32],
    flags: u32,
) -> RuntimeResult<(*mut UObject, *mut UObject)> {
    let package_name = native_name_for(name);
    let package_name_index = access.intern(name, crate::name_owner::FindName::Add)?;
    let root = find_package_root(access, package_name_index)?;
    if !root.is_null()
        && let Some(linker) = linker_for_root(access, root)
    {
        return Ok((root, linker));
    }
    let linker =
        unsafe { get_package_linker(access, Path::new(&package_name), flags, ptr::null_mut(), None) }
            .map_err(|error| error.with_context("UObject::GetPackageLinker"))?;
    let root = unsafe { (*linker.cast::<OwnedLinkerLoad>()).raw.base.linker_root.cast::<UObject>() };
    if root.is_null() {
        return Err(RuntimeError::new("Package linker has no root").with_context(&package_name));
    }
    Ok((root, linker))
}

pub(crate) fn export_outer_name(linker: *mut UObject, index: i32) -> RuntimeResult<i32> {
    let owner = linker.cast::<OwnedLinkerLoad>();
    if index == 0 {
        let root = unsafe { (*owner).raw.base.linker_root.cast::<UObject>() };
        if root.is_null() {
            return Err(RuntimeError::new("Linker has no package root"));
        }
        return Ok(i32::from_ne_bytes(unsafe { (*root).name }));
    }
    if index < 0 {
        let row = import_row_from_index(index, "Import outer index out of range")?;
        let map = unsafe { &(*owner).raw.base.import_map };
        if row >= map.num.max(0) as usize || map.data.is_null() {
            return Err(RuntimeError::new("Import outer index out of range"));
        }
        return Ok(i32::from_ne_bytes(
            unsafe { ptr::read_unaligned(map.data.cast::<FObjectImport>().add(row)) }.object_name,
        ));
    }
    let row = usize::try_from(index - 1).map_err(|_| RuntimeError::new("Export outer index out of range"))?;
    let map = unsafe { &(*owner).raw.base.export_map };
    if row >= map.num.max(0) as usize || map.data.is_null() {
        return Err(RuntimeError::new("Export outer index out of range"));
    }
    Ok(i32::from_ne_bytes(
        unsafe { ptr::read_unaligned(map.data.cast::<FObjectExport>().add(row)) }.object_name,
    ))
}

pub(super) fn find_export_row(
    linker: *mut UObject,
    class_name: i32,
    class_package: i32,
    object_name: i32,
    outer_name: i32,
) -> RuntimeResult<Option<usize>> {
    let owner = linker.cast::<OwnedLinkerLoad>();
    let map = unsafe { (*owner).raw.base.export_map };
    if map.num > 0 && map.data.is_null() {
        return Err(RuntimeError::new("Export table has no backing storage"));
    }
    for row in 0..map.num.max(0) as usize {
        let export = unsafe { ptr::read_unaligned(map.data.cast::<FObjectExport>().add(row)) };
        if i32::from_ne_bytes(export.object_name) != object_name {
            continue;
        }
        let (candidate_class, candidate_package) = export_class_key(linker, export)?;
        if candidate_class != class_name || candidate_package != class_package {
            continue;
        }
        if export_outer_name(linker, export.package_index)? == outer_name {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

/// Creates and preloads one class export.
///
/// # Safety
/// `linker` is a live initialized owned linker and `row` is a valid export index.
pub(super) unsafe fn create_class_export(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    row: usize,
) -> RuntimeResult<*mut UObject> {
    let class = unsafe { create_export(access, linker, row)? };
    unsafe {
        preload(access, class)?;
    }
    Ok(class)
}

/// Creates one canonical export object, resolving its class layout before construction.
///
/// # Safety
/// `linker` is a live initialized owned linker and `row` is a valid export index.
pub(crate) unsafe fn create_export(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    row: usize,
) -> RuntimeResult<*mut UObject> {
    let export_ptr = unsafe { export_slot(linker, row)? };
    let export = unsafe { ptr::read_unaligned(export_ptr) };
    let existing = export._object.cast::<UObject>();
    if !existing.is_null() {
        return Ok(existing);
    }
    let context_flags = unsafe { (*linker.cast::<OwnedLinkerLoad>()).raw.base._context_flags };
    if !crate::linker_runtime::export_matches_context(export.object_flags, context_flags) {
        return Ok(ptr::null_mut());
    }
    if unsafe { export_loading_state(linker, row)? } != 0 {
        return Err(RuntimeError::new("Cyclic export construction").with_context(&format!("export {row}")));
    }
    unsafe {
        set_export_loading_state(linker, row, 1)?;
    }
    let result = unsafe { create_export_body(access, linker, row, export) };
    let reset = unsafe { set_export_loading_state(linker, row, 0) };
    match (result, reset) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Ok(object), Ok(())) => Ok(object),
    }
}

/// # Safety
/// `linker` is a live initialized owned linker and `row` is a valid export index.
pub(super) unsafe fn export_slot(linker: *mut UObject, row: usize) -> RuntimeResult<*mut FObjectExport> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null LinkerLoad"));
    }
    let map = unsafe { (*linker.cast::<OwnedLinkerLoad>()).raw.base.export_map };
    if row >= map.num.max(0) as usize || map.data.is_null() {
        return Err(RuntimeError::new("Export index out of range"));
    }
    Ok(unsafe { map.data.cast::<FObjectExport>().add(row) })
}

/// # Safety
/// `linker` is a live initialized owned linker and `row` is a valid export index.
unsafe fn export_loading_state(linker: *mut UObject, row: usize) -> RuntimeResult<u8> {
    let tail = unsafe { &*tail_ptr(linker)? };
    tail.export_loading.get(row).copied().ok_or_else(|| RuntimeError::new("Export state index out of range"))
}

/// # Safety
/// `linker` is a live initialized owned linker and `row` is a valid export index.
unsafe fn set_export_loading_state(linker: *mut UObject, row: usize, state: u8) -> RuntimeResult<()> {
    let tail = unsafe { &mut *tail_mut_ptr(linker)? };
    let slot = tail
        .export_loading
        .get_mut(row)
        .ok_or_else(|| RuntimeError::new("Export state index out of range"))?;
    *slot = state;
    Ok(())
}

/// Resolves class and outer objects, then publishes one export instance.
///
/// # Safety
/// `linker` and all resolved exports remain live canonical objects on the engine thread.
unsafe fn create_export_body(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    row: usize,
    export: FObjectExport,
) -> RuntimeResult<*mut UObject> {
    let linker_index =
        i32::try_from(row).map_err(|_| RuntimeError::new("Export index exceeds linker index range"))?;
    let name_index = i32::from_ne_bytes(export.object_name);
    let owner = linker.cast::<OwnedLinkerLoad>();
    let root = unsafe { (*owner).raw.base.linker_root.cast::<UObject>() };
    let class = if export.class_index == 0 {
        access.native_class("Class")?.cast::<UObject>()
    } else {
        unsafe { resolve_index(access, linker, export.class_index)? }
    };
    unsafe {
        preload(access, class)?;
    }
    let export_ptr = unsafe { export_slot(linker, row)? };
    let existing = unsafe { ptr::read_unaligned(ptr::addr_of!((*export_ptr)._object)) }.cast::<UObject>();
    if !existing.is_null() {
        return Ok(existing);
    }
    let outer = if export.package_index == 0 {
        root
    } else {
        unsafe { resolve_index(access, linker, export.package_index)? }
    };
    let load = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
    let flags = (export.object_flags & load.load_mask) | load.need_load | load.need_post_load;
    let published = unsafe { access.find_object(class.cast(), outer, name_index, true) };
    // Only a published NativeSpec class or the canonical owner of this exact
    // export may be reused; flags and a merely registered linker prove neither.
    let published_reusable = if published.is_null() {
        false
    } else {
        let attached = unsafe { (*published)._linker }.cast::<UObject>();
        let canonical_export = unsafe { owner_export_identity(access, published) }
            .is_ok_and(|(owner, original_row)| owner == linker && original_row == row);
        let native_class = class == access.native_class("Class")?.cast::<UObject>()
            && (attached.is_null() || canonical_export)
            && access.script_object_origin(published).is_ok_and(|origin| origin.is_native_class());
        native_class || canonical_export
    };
    let object = if published_reusable {
        if let Some(package) = unsafe { (*tail_ptr(linker)?).frozen_package } {
            access.attach_frozen_script_export(published, package, linker_index)?;
        }
        unsafe {
            (*published).object_flags |= flags;
        }
        published
    } else {
        unsafe {
            access.construct_package_export(
                class.cast(),
                outer,
                name_index,
                flags,
                (*tail_ptr(linker)?).frozen_package,
                linker_index,
            )?
        }
    };
    unsafe {
        (*object)._linker = linker.cast();
        (*object)._linker_index = linker_index;
        let export_ptr = export_slot(linker, row)?;
        ptr::write_unaligned(ptr::addr_of_mut!((*export_ptr)._object), object.cast());
    }
    unsafe {
        (*access.loader_state()).loaded_objects.push(object);
    }
    if class == access.native_class("Class")?.cast::<UObject>() && export.super_index != 0 {
        let super_class = unsafe { resolve_index(access, linker, export.super_index)? };
        if super_class.is_null() {
            return Err(RuntimeError::new("Class export has a null superclass"));
        }
        unsafe {
            (*object.cast::<hp2_abi::engine::generated::UField>()).super_field = super_class.cast();
        }
        unsafe {
            access.inherit_class_metadata(object.cast(), super_class.cast())?;
        }
    }
    Ok(object)
}

impl ArchiveMapping for LinkerMapping<'_> {
    fn load_object(&self, index: i32) -> RuntimeResult<*mut UObject> {
        unsafe { resolve_index(self.access, self.linker, index) }
    }
    fn save_object(&self, object: *mut UObject) -> RuntimeResult<i32> {
        let owner = self.linker.cast::<OwnedLinkerLoad>();
        let raw = unsafe { &(*owner).raw };
        for row in 0..raw.base.export_map.num.max(0) as usize {
            let export =
                unsafe { ptr::read_unaligned(raw.base.export_map.data.cast::<FObjectExport>().add(row)) };
            if export._object.cast::<UObject>() == object {
                return i32::try_from(row + 1)
                    .map_err(|_| RuntimeError::new("Export index exceeds package index range"));
            }
        }
        for row in 0..raw.base.import_map.num.max(0) as usize {
            let import =
                unsafe { ptr::read_unaligned(raw.base.import_map.data.cast::<FObjectImport>().add(row)) };
            if import.x_object.cast::<UObject>() == object {
                return Ok(-i32::try_from(row + 1)
                    .map_err(|_| RuntimeError::new("Import index exceeds package index range"))?);
            }
        }
        Err(RuntimeError::new("Object is not mapped by linker"))
    }
    fn load_name(&self, local_index: i32) -> RuntimeResult<i32> {
        let owner = self.linker.cast::<OwnedLinkerLoad>();
        let raw = unsafe { &(*owner).raw.base.name_map };
        let row =
            usize::try_from(local_index).map_err(|_| RuntimeError::new("Package name index out of range"))?;
        if row >= raw.num.max(0) as usize {
            return Err(RuntimeError::new("Package name index out of range"));
        }
        Ok(unsafe { ptr::read_unaligned(raw.data.cast::<FName>().add(row)) }.index)
    }
    fn save_name(&self, global_index: i32) -> RuntimeResult<i32> {
        let owner = self.linker.cast::<OwnedLinkerLoad>();
        let raw = unsafe { &(*owner).raw.base.name_map };
        for row in 0..raw.num.max(0) as usize {
            if unsafe { ptr::read_unaligned(raw.data.cast::<FName>().add(row)) }.index == global_index {
                return i32::try_from(row)
                    .map_err(|_| RuntimeError::new("Package name index exceeds archive range"));
            }
        }
        Err(RuntimeError::new("Name is not mapped by linker"))
    }
    fn visit_object(&self, object_slot: *mut *mut UObject) -> RuntimeResult<()> {
        if object_slot.is_null() {
            return Err(RuntimeError::new("Null linker object reference slot"));
        }
        let object = unsafe { ptr::read_unaligned(object_slot) };
        if object.is_null() {
            return Ok(());
        }
        let _ = self.save_object(object)?;
        Ok(())
    }
    fn visit_name(&self, name_index: i32) -> RuntimeResult<()> {
        self.save_name(name_index).map(|_| ())
    }
    fn linker_identity(&self) -> Option<*mut UObject> {
        Some(self.linker)
    }
}
