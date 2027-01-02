//! Import resolution and verification, including shareware fallbacks and class
//! imports.

use super::*;

/// Resolves a serialized object index through the canonical linker arrays.
///
/// # Safety
/// `linker` is a live initialized owned linker; recursive resolution is engine-thread-only.
pub(crate) unsafe fn resolve_index(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    index: i32,
) -> RuntimeResult<*mut UObject> {
    if index == 0 {
        return Ok(ptr::null_mut());
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    if index > 0 {
        let row = usize::try_from(index - 1).map_err(|_| RuntimeError::new("Export index out of range"))?;
        let map = unsafe { (*owner).raw.base.export_map };
        if row >= map.num.max(0) as usize || (map.num > 0 && map.data.is_null()) {
            return Err(RuntimeError::new("Export index out of range"));
        }
        return unsafe { create_export(access, linker, row) };
    }
    let row = import_row_from_index(index, "Import index out of range")?;
    let map = unsafe { (*owner).raw.base.import_map };
    if row >= map.num.max(0) as usize || (map.num > 0 && map.data.is_null()) {
        return Err(RuntimeError::new("Import index out of range"));
    }
    let import = unsafe { ptr::read_unaligned(map.data.cast::<FObjectImport>().add(row)) };
    if !import.x_object.is_null() {
        let object = import.x_object.cast::<UObject>();
        if is_core_class_import(&import) {
            // Bind a matching package export onto the registered class before
            // preloading its reflected metadata. Keep the import cache canonical.
            let mut should_preload = !unsafe { (*object)._linker }.is_null();
            if !should_preload
                && let Some(bound) = unsafe { resolve_class_import_export(access, linker, row)? }
            {
                if bound.is_null() {
                    let slot = import_slot(linker, row)?;
                    unsafe {
                        ptr::write_unaligned(ptr::addr_of_mut!((*slot).x_object), ptr::null_mut());
                    }
                    return Ok(ptr::null_mut());
                }
                if bound != object {
                    return Err(RuntimeError::new("Class import export replaced its canonical object"));
                }
                if unsafe { (*object)._linker }.is_null() {
                    return Err(RuntimeError::new("Class import export did not attach linker identity"));
                }
                should_preload = true;
            }
            if should_preload {
                unsafe {
                    preload(access, object)?;
                }
            }
        }
        return Ok(object);
    }
    {
        let tail = unsafe { &mut *tail_mut_ptr(linker)? };
        if tail
            .import_loading
            .get(row)
            .copied()
            .ok_or_else(|| RuntimeError::new("Import state index out of range"))?
            != 0
        {
            return Err(
                RuntimeError::new("Cyclic package import resolution").with_context(&format!("import {row}"))
            );
        }
        tail.import_loading[row] = 1;
    }
    let resolved = unsafe {
        (|| -> RuntimeResult<*mut UObject> {
            match verify_import(access, linker, row) {
                Err(error) => Err(error),
                Ok(true) => Ok(ptr::null_mut()),
                Ok(false) => {
                    let current_map = (*owner).raw.base.import_map;
                    let current = ptr::read_unaligned(current_map.data.cast::<FObjectImport>().add(row));
                    if current.source_index != -1 {
                        if current.source_linker.is_null() {
                            Err(RuntimeError::new("Resolved import has no source linker"))
                        } else {
                            resolve_index(
                                access,
                                current.source_linker.cast(),
                                export_index_from_row(current.source_index)?,
                            )
                        }
                    } else {
                        match resolve_import_body(access, linker, &current) {
                            Ok(object) if object.is_null() => {
                                match try_shareware_import(access, linker, row)? {
                                    Some(object) => Ok(object),
                                    None => Ok(ptr::null_mut()),
                                }
                            }
                            Ok(object) => Ok(object),
                            Err(error) if is_missing_import(&error) => {
                                match try_shareware_import(access, linker, row)? {
                                    Some(object) => Ok(object),
                                    None => Err(error),
                                }
                            }
                            Err(error) => Err(error),
                        }
                    }
                }
            }
        })()
    };
    unsafe {
        (&mut (*tail_mut_ptr(linker)?).import_loading)[row] = 0;
    }
    match resolved {
        Ok(object) => {
            let map = unsafe { (*owner).raw.base.import_map };
            let slot = unsafe { map.data.cast::<FObjectImport>().add(row) };
            unsafe {
                ptr::write_unaligned(ptr::addr_of_mut!((*slot).x_object), object.cast());
            }
            if !object.is_null() {
                unsafe {
                    (*access.loader_state()).pending_imports = true;
                }
            }
            // Publish the import before loading class fields so reentrant self-imports
            // observe the canonical class and the class preloading guard.
            if !object.is_null() && is_core_class_import(&import) {
                unsafe {
                    preload(access, object)?;
                }
            }
            Ok(object)
        }
        Err(error)
            if unsafe { (*owner).raw.load_flags }
                & hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.forgiving
                != 0
                && is_missing_import(&error) =>
        {
            mark_broken_import(owner);
            let map = unsafe { (*owner).raw.base.import_map };
            let slot = unsafe { map.data.cast::<FObjectImport>().add(row) };
            unsafe {
                ptr::write_unaligned(ptr::addr_of_mut!((*slot).x_object), ptr::null_mut());
            }
            Ok(ptr::null_mut())
        }
        Err(error) => Err(error.with_context(&format!("import {row}"))),
    }
}

fn mark_broken_import(owner: *mut OwnedLinkerLoad) {
    let root = unsafe { (*owner).raw.base.linker_root.cast::<crate::core_records::PackageRecord>() };
    if !root.is_null() {
        unsafe {
            (*root).package_flags |= hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.broken_links;
        }
    }
}

fn is_missing_import(error: &RuntimeError) -> bool {
    ["Unresolved package import", "Unresolved import class", "Unresolved package import outer"]
        .iter()
        .any(|text| error.diagnostic().iter().copied().eq(text.chars().map(u32::from)))
}
fn import_slot(linker: *mut UObject, row: usize) -> RuntimeResult<*mut FObjectImport> {
    let map = unsafe { (*linker.cast::<OwnedLinkerLoad>()).raw.base.import_map };
    if row >= map.num.max(0) as usize || map.data.is_null() {
        return Err(RuntimeError::new("Import index out of range"));
    }
    Ok(unsafe { map.data.cast::<FObjectImport>().add(row) })
}

pub(super) fn verify_linker_imports(access: CoreAccess<'_>, linker: *mut UObject) -> RuntimeResult<()> {
    let owner = linker.cast::<OwnedLinkerLoad>();
    if unsafe { (*tail_ptr(linker)?).verified } {
        return Ok(());
    }
    let root = unsafe { (*owner).raw.base.linker_root.cast::<UObject>() };
    if root.is_null() {
        return Err(RuntimeError::new("Linker has no package root"));
    }
    let package_class = access.native_class("Package")?;
    if unsafe { crate::object_model::is_a(root.cast(), package_class.cast()) } {
        let package = root.cast::<crate::core_records::PackageRecord>();
        unsafe {
            (*package).package_flags &= !hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.broken_links;
        }
    }
    let count = unsafe { (*owner).raw.base.import_map.num.max(0) };
    for row in 0..count {
        verify_import(access, linker, row as usize)?;
    }
    unsafe {
        (*tail_mut_ptr(linker)?).verified = true;
    }
    Ok(())
}

fn verify_import(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    selected_import_row: usize,
) -> RuntimeResult<bool> {
    verify_import_at_depth(access, linker, selected_import_row, 0)
}

fn verify_import_at_depth(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    selected_import_row: usize,
    depth: usize,
) -> RuntimeResult<bool> {
    let owner = linker.cast::<OwnedLinkerLoad>();
    let import = unsafe { ptr::read_unaligned(import_slot(linker, selected_import_row)?) };
    if depth >= unsafe { (*owner).raw.base.import_map.num.max(0) as usize } {
        return Err(RuntimeError::new("Cyclic package import resolution")
            .with_context(&format!("import {selected_import_row}")));
    }
    if import.source_index < -1 {
        return Err(RuntimeError::new("Invalid resolved import index"));
    }
    if import.source_index >= 0 {
        if import.source_linker.is_null() {
            return Err(RuntimeError::new("Resolved import has no source linker"));
        }
        return Ok(false);
    }
    let constants = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
    let parent = import.package_index;
    let (source, parent_source_index) = if parent == 0 {
        if i32::from_ne_bytes(import.class_name) != constants.package
            || i32::from_ne_bytes(import.class_package) != constants.core
        {
            return Err(RuntimeError::new("Invalid top-level package import")
                .with_context(&native_name_for(&access.name_text(i32::from_ne_bytes(import.object_name))?)));
        }
        let name = access.name_text(i32::from_ne_bytes(import.object_name))?;
        let linker_flags = unsafe { (*owner).raw.load_flags } & constants.propagate;
        let package_flags = constants.throw_flag | linker_flags;
        let (_, source) = package_root_and_linker_flags(access, &name, package_flags)?;
        (source, -1)
    } else {
        if parent > 0 {
            return Err(RuntimeError::new("Invalid positive import outer"));
        }
        let source_import_row = import_row_from_index(parent, "Import outer index out of range")?;
        verify_import_at_depth(access, linker, source_import_row, depth + 1)?;
        let source_import_map = unsafe { (*owner).raw.base.import_map };
        if source_import_row >= source_import_map.num.max(0) as usize || source_import_map.data.is_null() {
            return Err(RuntimeError::new("Import outer index out of range"));
        }
        let source_import = unsafe {
            ptr::read_unaligned(source_import_map.data.cast::<FObjectImport>().add(source_import_row))
        };
        if source_import.source_index < -1 {
            return Err(RuntimeError::new("Invalid resolved import outer index"));
        }
        if source_import.source_linker.is_null() {
            return Err(RuntimeError::new("Resolved import outer has no source linker"));
        }
        (source_import.source_linker.cast(), source_import.source_index)
    };
    if source.is_null() {
        return Err(RuntimeError::new("Import source linker is null"));
    }
    unsafe {
        ptr::write_unaligned(
            ptr::addr_of_mut!((*import_slot(linker, selected_import_row)?).source_linker),
            source.cast(),
        );
    }
    let name = i32::from_ne_bytes(import.object_name);
    let class_name = i32::from_ne_bytes(import.class_name);
    let object_class = class_name;
    let class_package = i32::from_ne_bytes(import.class_package);
    let hash = crate::linker_runtime::hash_names(
        name,
        class_name,
        class_package,
        constants.unreal_i,
        constants.unreal_share,
    ) as usize
        & 255;
    let source_owner = source.cast::<OwnedLinkerLoad>();
    let export_count = unsafe { (*source_owner).raw.base.export_map.num.max(0) as usize };
    let export_data = unsafe { (*source_owner).raw.base.export_map.data };
    if export_count != 0 && export_data.is_null() {
        return Err(RuntimeError::new("Export table has no backing storage"));
    }
    let mut export_row = unsafe { (*source_owner).raw.export_hash[hash] };
    let mut visited = 0usize;
    while export_row != -1 {
        if visited >= export_count {
            return Err(RuntimeError::new("Cyclic export hash chain"));
        }
        visited += 1;
        let export_table_row =
            usize::try_from(export_row).map_err(|_| RuntimeError::new("Invalid export hash index"))?;
        if export_table_row >= export_count {
            return Err(RuntimeError::new("Export hash index out of range"));
        }
        let export_ptr = unsafe { export_data.cast::<FObjectExport>().add(export_table_row) };
        let export = unsafe { ptr::read_unaligned(export_ptr) };
        let (candidate_class, candidate_package) = export_class_key(source, export)?;
        let class_hack = class_package == constants.unreal_i && candidate_package == constants.unreal_share;
        if i32::from_ne_bytes(export.object_name) == name
            && candidate_class == class_name
            && (candidate_package == class_package || class_hack)
            && (parent >= 0 || parent_matches(export.package_index, parent_source_index))
        {
            if export.object_flags & constants.public_flag == 0 {
                if unsafe { (*owner).raw.load_flags } & constants.forgiving != 0 {
                    let root =
                        unsafe { (*owner).raw.base.linker_root.cast::<crate::core_records::PackageRecord>() };
                    if !root.is_null() {
                        unsafe {
                            (*root).package_flags |= constants.broken_links;
                        }
                    }
                    return Ok(true);
                }
                return Err(RuntimeError::new("Private package import")
                    .with_context(&native_name_for(&access.name_text(name)?)));
            }
            unsafe {
                ptr::write_unaligned(
                    ptr::addr_of_mut!((*import_slot(linker, selected_import_row)?).source_index),
                    export_row,
                );
            }
            break;
        }
        export_row = unsafe { ptr::read_unaligned(ptr::addr_of!((*export_ptr)._i_hash_next)) };
    }
    let mesh_name = access.intern_str("Mesh", crate::name_owner::FindName::Find)?;
    if object_class == mesh_name {
        let lod_mesh = access.intern_str("LodMesh", crate::name_owner::FindName::Find)?;
        unsafe {
            ptr::write_unaligned(
                ptr::addr_of_mut!((*import_slot(linker, selected_import_row)?).class_name),
                lod_mesh.to_ne_bytes(),
            );
        }
        // The legacy retry runs after the initial hash lookup, including a hit.
        let retry_hash = crate::linker_runtime::hash_names(
            name,
            lod_mesh,
            class_package,
            constants.unreal_i,
            constants.unreal_share,
        ) as usize
            & 255;
        let mut retry = unsafe { (*source_owner).raw.export_hash[retry_hash] };
        let mut visited = 0usize;
        while retry != -1 {
            if visited >= export_count {
                return Err(RuntimeError::new("Cyclic export hash chain"));
            }
            visited += 1;
            let retry_row =
                usize::try_from(retry).map_err(|_| RuntimeError::new("Invalid export hash index"))?;
            if retry_row >= export_count {
                return Err(RuntimeError::new("Export hash index out of range"));
            }
            let export_ptr = unsafe { export_data.cast::<FObjectExport>().add(retry_row) };
            let export = unsafe { ptr::read_unaligned(export_ptr) };
            let (candidate_class, candidate_package) = export_class_key(source, export)?;
            if i32::from_ne_bytes(export.object_name) == name
                && candidate_class == lod_mesh
                && (candidate_package == class_package
                    || (class_package == constants.unreal_i && candidate_package == constants.unreal_share))
                && (parent >= 0 || parent_matches(export.package_index, parent_source_index))
            {
                if export.object_flags & constants.public_flag == 0 {
                    if unsafe { (*owner).raw.load_flags } & constants.forgiving != 0 {
                        let root = unsafe {
                            (*owner).raw.base.linker_root.cast::<crate::core_records::PackageRecord>()
                        };
                        if !root.is_null() {
                            unsafe {
                                (*root).package_flags |= constants.broken_links;
                            }
                        }
                        return Ok(true);
                    }
                    return Err(RuntimeError::new("Private package import")
                        .with_context(&native_name_for(&access.name_text(name)?)));
                }
                unsafe {
                    ptr::write_unaligned(
                        ptr::addr_of_mut!((*import_slot(linker, selected_import_row)?).source_index),
                        retry,
                    );
                }
                break;
            }
            retry = unsafe { ptr::read_unaligned(ptr::addr_of!((*export_ptr)._i_hash_next)) };
        }
    }
    Ok(false)
}

fn parent_matches(source_package: i32, parent_source: i32) -> bool {
    source_package == 0 || (parent_source != -1 && parent_source.wrapping_add(1) == source_package)
}

unsafe fn try_shareware_import(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    row: usize,
) -> RuntimeResult<Option<*mut UObject>> {
    let owner = linker.cast::<OwnedLinkerLoad>();
    let map = unsafe { (*owner).raw.base.import_map };
    if row >= map.num.max(0) as usize || map.data.is_null() {
        return Err(RuntimeError::new("Import index out of range"));
    }
    let import_ptr = unsafe { map.data.cast::<FObjectImport>().add(row) };
    let import = unsafe { ptr::read_unaligned(import_ptr) };
    if import.package_index >= 0 || import.source_linker.is_null() {
        return Ok(None);
    }
    let parent_row = import_row_from_index(import.package_index, "Import outer index out of range")?;
    if parent_row >= map.num.max(0) as usize {
        return Err(RuntimeError::new("Import outer index out of range"));
    }
    let parent = unsafe { ptr::read_unaligned(map.data.cast::<FObjectImport>().add(parent_row)) };
    if parent.package_index != 0 {
        return Ok(None);
    }
    let source = import.source_linker.cast::<UObject>();
    let root = unsafe { (*source.cast::<OwnedLinkerLoad>()).raw.base.linker_root.cast::<UObject>() };
    if root.is_null() {
        return Err(RuntimeError::new("Import source linker has no package root"));
    }
    let root_name = access.name_text(i32::from_ne_bytes(unsafe { (*root).name }))?;
    if !root_name.iter().copied().eq("UnrealI".chars().map(u32::from)) {
        return Ok(None);
    }

    let core = access.intern_str("Core", crate::name_owner::FindName::Add)?;
    let package = access.intern_str("Package", crate::name_owner::FindName::Add)?;
    let share = access.intern_str("UnrealShare", crate::name_owner::FindName::Add)?;
    let tail = unsafe { tail_mut_ptr(linker)? };
    let imports = unsafe { &mut (*tail).imports };
    let new_row = imports.len();
    let new_count = i32::try_from(
        new_row.checked_add(1).ok_or_else(|| RuntimeError::new("Import index exceeds linker index range"))?,
    )
    .map_err(|_| RuntimeError::new("Import index exceeds linker index range"))?;
    let mut import: FObjectImport = unsafe { std::mem::zeroed() };
    import.class_package = core.to_ne_bytes();
    import.class_name = package.to_ne_bytes();
    import.object_name = share.to_ne_bytes();
    import.source_index = -1;
    imports.push(import);
    unsafe {
        (*tail).import_loading.push(0);
    }
    let max = i32::try_from(imports.capacity())
        .map_err(|_| RuntimeError::new("Linker table exceeds array limit"))?;
    let header = TArrayRaw { data: imports.as_mut_ptr().cast(), num: new_count, max };
    unsafe {
        (*owner).raw.base.import_map = header;
        let updated_map = (*owner).raw.base.import_map;
        ptr::write_unaligned(
            ptr::addr_of_mut!((*updated_map.data.cast::<FObjectImport>().add(row)).package_index),
            new_count
                .checked_neg()
                .ok_or_else(|| RuntimeError::new("Import index exceeds linker index range"))?,
        );
    }
    let share_package = unsafe { resolve_index(access, linker, -new_count)? };
    if share_package.is_null() {
        return Ok(Some(ptr::null_mut()));
    }
    match verify_import(access, linker, row)? {
        true => Ok(Some(ptr::null_mut())),
        false => {
            let updated = unsafe {
                ptr::read_unaligned((*owner).raw.base.import_map.data.cast::<FObjectImport>().add(row))
            };
            if updated.source_index != -1 && !updated.source_linker.is_null() {
                unsafe {
                    resolve_index(
                        access,
                        updated.source_linker.cast(),
                        export_index_from_row(updated.source_index)?,
                    )
                }
                .map(Some)
            } else {
                unsafe { resolve_import_body(access, linker, &updated) }.map(Some)
            }
        }
    }
}

struct FindAnyContext {
    class: *mut UObject,
    name: i32,
    found: *mut UObject,
}

unsafe extern "C" fn match_any_import_object(
    object: *mut std::ffi::c_void,
    context: *mut std::ffi::c_void,
    matches: *mut i32,
) -> i32 {
    let object = object.cast::<UObject>();
    let context = context.cast::<FindAnyContext>();
    unsafe {
        *matches = (i32::from_ne_bytes((*object).name) == (*context).name
            && crate::object_model::is_a(object.cast(), (*context).class.cast())) as i32;
        if *matches != 0 {
            (*context).found = object;
        }
    }
    0
}

fn find_any_import_object(
    access: CoreAccess<'_>,
    class: *mut UObject,
    name: i32,
) -> RuntimeResult<*mut UObject> {
    let mut context = FindAnyContext { class, name, found: ptr::null_mut() };
    let mut index = -1;
    unsafe {
        crate::object_storage::next_index(
            access.storage(),
            &mut index,
            (&mut context as *mut FindAnyContext).cast(),
            match_any_import_object,
        )
    }
    .map_err(|_| RuntimeError::new("Canonical object scan failed"))?;
    Ok(context.found)
}

fn package_for_import(linker: *mut UObject, import: &FObjectImport) -> RuntimeResult<*mut UObject> {
    let mut parent = import.package_index;
    if parent >= 0 {
        return Ok(ptr::null_mut());
    }
    loop {
        let row = import_row_from_index(parent, "Import package index out of range")?;
        let ancestor = unsafe { ptr::read_unaligned(import_slot(linker, row)?) };
        if ancestor.package_index == 0 {
            let mut package = ancestor.x_object.cast::<UObject>();
            // Metadata verification can own the linker root before resolving its package import.
            if package.is_null() && !ancestor.source_linker.is_null() {
                package = unsafe {
                    (*ancestor.source_linker.cast::<OwnedLinkerLoad>()).raw.base.linker_root.cast::<UObject>()
                };
            }
            return if package.is_null() {
                Err(RuntimeError::new("Unresolved package import"))
            } else {
                Ok(package)
            };
        }
        if ancestor.package_index > 0 {
            return Err(RuntimeError::new("Invalid positive import outer"));
        }
        parent = ancestor.package_index;
    }
}

fn is_core_class_import(import: &FObjectImport) -> bool {
    let constants = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
    i32::from_ne_bytes(import.class_package) == constants.core
        && i32::from_ne_bytes(import.class_name) == constants.class_name
}

unsafe fn resolve_class_import_export(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    row: usize,
) -> RuntimeResult<Option<*mut UObject>> {
    let import = unsafe { ptr::read_unaligned(import_slot(linker, row)?) };
    if !is_core_class_import(&import) {
        return Ok(None);
    }
    if import.source_index == -1 && import.source_linker.is_null() {
        match import.package_index {
            0 => return Ok(None),
            parent if parent > 0 => {
                return Err(RuntimeError::new("Invalid positive import outer"));
            }
            parent => {
                let parent_row = import_row_from_index(parent, "Import outer index out of range")?;
                let parent = unsafe { ptr::read_unaligned(import_slot(linker, parent_row)?) };
                if parent.source_linker.is_null() {
                    return Ok(None);
                }
            }
        }
    }
    if verify_import(access, linker, row)? {
        return Ok(Some(ptr::null_mut()));
    }
    let verified = unsafe { ptr::read_unaligned(import_slot(linker, row)?) };
    if verified.source_index == -1 {
        return Ok(None);
    }
    let export_row = usize::try_from(verified.source_index)
        .map_err(|_| RuntimeError::new("Invalid resolved import index"))?;
    unsafe { create_export(access, verified.source_linker.cast(), export_row) }.map(Some)
}

unsafe fn resolve_import_body(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    import: &FObjectImport,
) -> RuntimeResult<*mut UObject> {
    let class_package = access.name_text(i32::from_ne_bytes(import.class_package))?;
    let class_name = access.name_text(i32::from_ne_bytes(import.class_name))?;
    let object_name = access.name_text(i32::from_ne_bytes(import.object_name))?;
    let package_core = class_package.iter().copied().eq("Core".chars().map(u32::from));
    let class_is_package = class_name.iter().copied().eq("Package".chars().map(u32::from));
    let display_name = native_name_for(&object_name);
    if package_core && class_is_package && import.package_index == 0 {
        if !import.source_linker.is_null() {
            let root = unsafe {
                (*import.source_linker.cast::<OwnedLinkerLoad>()).raw.base.linker_root.cast::<UObject>()
            };
            if !root.is_null() {
                return Ok(root);
            }
        }
        let (root, _) = package_root_and_linker(access, &object_name)?;
        return Ok(root);
    }
    let outer = if import.package_index == 0 {
        ptr::null_mut()
    } else {
        unsafe { resolve_index(access, linker, import.package_index)? }
    };
    if outer.is_null() {
        return Err(RuntimeError::new("Unresolved package import outer").with_context(&display_name));
    }
    let class = if package_core {
        access.native_class(&native_name_for(&class_name))?
    } else {
        let (package_root, source) = package_root_and_linker(access, &class_package)?;
        let class_name_index = access.intern(&class_name, crate::name_owner::FindName::Add)?;
        let class_meta = access.native_class("Class")?;
        let mut class = unsafe { access.find_object(class_meta, package_root, class_name_index, true) };
        if class.is_null() {
            let class_meta_name = access.intern_str("Class", crate::name_owner::FindName::Find)?;
            let core_name = access.intern_str("Core", crate::name_owner::FindName::Find)?;
            let package_name = i32::from_ne_bytes(unsafe { (*package_root).name });
            let row = find_export_row(source, class_meta_name, core_name, class_name_index, package_name)?
                .ok_or_else(|| {
                    RuntimeError::new("Unresolved import class").with_context(&format!(
                        "{}.{}",
                        native_name_for(&class_package),
                        native_name_for(&class_name)
                    ))
                })?;
            class = unsafe { create_class_export(access, source, row)? };
        }
        class.cast::<hp2_abi::engine::generated::UClass>()
    };
    let name_index = i32::from_ne_bytes(import.object_name);
    let object = unsafe { access.find_object(class, outer, name_index, true) };
    let constants = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
    let required = constants.public_flag | constants.native | constants.transient;
    if !object.is_null() && unsafe { (*object).object_flags & required == required } {
        return Ok(object);
    }
    let safe_replace = unsafe { (*class.cast::<hp2_abi::engine::generated::UClass>()).class_flags }
        & constants.safe_replace
        != 0;
    let package = package_for_import(linker, import)?;
    if !package.is_null() {
        let object = unsafe { access.find_object(class, package, name_index, true) };
        if !object.is_null() && unsafe { (*object).object_flags & required == required } {
            return Ok(object);
        }
    }
    if safe_replace {
        return Ok(ptr::null_mut());
    }
    let object = find_any_import_object(access, class.cast(), name_index)?;
    if !object.is_null() {
        return Ok(object);
    }
    Err(RuntimeError::new("Unresolved package import").with_context(&display_name))
}
