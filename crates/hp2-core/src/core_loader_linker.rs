//! Package linker acquisition and teardown on failure, archive state, export lookup
//! and the export hash, and linker tail access.

use super::*;

/// Acquires package metadata without constructing unrelated exports.
///
/// # Safety
/// Core classes are initialized, and `parent` is null or a live package on the engine thread.
pub(crate) unsafe fn get_package_linker(
    access: CoreAccess<'_>,
    path: &Path,
    flags: u32,
    parent: *mut UObject,
    expected_guid: Option<&[u32; 4]>,
) -> RuntimeResult<*mut UObject> {
    unsafe { with_load_scope(access, || get_package_linker_body(access, path, flags, parent, expected_guid)) }
}

pub(super) unsafe fn get_package_linker_body(
    access: CoreAccess<'_>,
    path: &Path,
    flags: u32,
    parent: *mut UObject,
    expected_guid: Option<&[u32; 4]>,
) -> RuntimeResult<*mut UObject> {
    // Resolve saved requests before either existing-linker shortcut can return.
    // Extensionless requests may resolve to a saved package through search paths.
    let save_candidate = saved_package_admission::is_saved(path)
        || path.extension().is_none()
        || path.as_os_str().as_encoded_bytes().contains(&b'\\');
    let resolved = if save_candidate { package_path(access, path)? } else { None };
    if saved_package_admission::is_saved(path) && resolved.is_none() {
        // Even an absent explicit saved path must not bypass admission through a parent.
        return Err(saved_package_admission::unresolved_error(access, path));
    }
    if let Some(package) = access.content_profile().and_then(|profile| profile.package_override(path))
        && expected_guid.is_some_and(|guid| *guid != package.guid)
    {
        return Err(RuntimeError::new("Package GUID does not match admitted replacement")
            .with_context(&path.display().to_string()));
    }
    if !parent.is_null()
        && let Some(linker) = linker_for_root(access, parent)
    {
        if save_candidate
            && resolved.is_none()
            && unsafe { (*tail_ptr(linker)?).path.as_deref().is_some_and(saved_package_admission::is_saved) }
        {
            return Err(saved_package_admission::unresolved_error(access, path));
        }
        let guid = unsafe {
            ptr::addr_of!((*linker.cast::<OwnedLinkerLoad>()).raw.base.summary.guid).read_unaligned()
        };
        if expected_guid.is_some_and(|expected| guid != *expected) {
            return Err(RuntimeError::new("Package GUID does not match the expected linker GUID")
                .with_context(&path.display().to_string()));
        }
        return Ok(linker);
    }
    let path = if let Some(guid) = expected_guid {
        let name = crate::native_path::path_to_units(path)?;
        let mut resolved = [0u32; 256];
        if !crate::package_file_owner::find_package_file(access, &name, Some(guid), &mut resolved)? {
            return Err(RuntimeError::new("Package file with expected GUID was not found")
                .with_context(&path.display().to_string()));
        }
        crate::native_path::path_from_units(&resolved)?
    } else {
        match resolved {
            Some(path) => path,
            None => package_path(access, path)?.ok_or_else(|| {
                RuntimeError::new("Package file was not found").with_context(&path.display().to_string())
            })?,
        }
    };
    let path = if expected_guid.is_some() && saved_package_admission::is_saved(&path) {
        let canonical = std::fs::canonicalize(crate::package_file_owner::system_path(access, &path))
            .map_err(|error| {
                RuntimeError::new("Package filename could not be resolved")
                    .with_context(&format!("{}: {error}", path.display()))
            })?;
        saved_package_admission::admit(access, &canonical)?;
        canonical
    } else {
        path
    };
    let override_name = access
        .content_profile()
        .and_then(|profile| profile.package_override(&path))
        .map(|package| package.logical_name.as_str());
    let package_name = override_name
        .or_else(|| {
            path.file_name().and_then(|value| value.to_str()).and_then(|value| value.split('.').next())
        })
        .ok_or_else(|| RuntimeError::new("Filename has no package name"))?;
    let package_name_index = access.intern_str(package_name, crate::name_owner::FindName::Add)?;
    let package_class = access.native_class("Package")?;
    let existing = if parent.is_null() { find_package_root(access, package_name_index)? } else { parent };
    let root = existing;
    if let Some(cached) = (!root.is_null()).then(|| linker_for_root(access, root)).flatten() {
        let tail = unsafe { &*tail_ptr(cached)? };
        if tail.loading || unsafe { (*cached.cast::<OwnedLinkerLoad>()).raw.base.success != 0 } {
            let guid = unsafe {
                ptr::addr_of!((*cached.cast::<OwnedLinkerLoad>()).raw.base.summary.guid).read_unaligned()
            };
            if expected_guid.is_some_and(|expected| guid != *expected) {
                return Err(RuntimeError::new("Package GUID does not match the expected linker GUID")
                    .with_context(&path.display().to_string()));
            }
            return Ok(cached);
        }
        return Err(
            RuntimeError::new("Package load previously failed").with_context(&path.display().to_string())
        );
    }
    let parts =
        open_package(access, &path).map_err(|error| error.with_context("ULinkerLoad::ULinkerLoad"))?;
    let authentication = crate::script_profile::authenticate_package(access, package_name, &parts)?;
    if let Some(package) = authentication.frozen_package {
        if !root.is_null() && find_package_root(access, package_name_index)? != root {
            return Err(RuntimeError::new("Frozen package root is not the canonical package"));
        }
        if unsafe { (*access.loader_state()).frozen_linkers[package.index()].is_some() } {
            return Err(RuntimeError::new("Frozen package already has an active linker"));
        }
    }
    if expected_guid.is_some_and(|guid| parts.summary.guid != *guid) {
        return Err(RuntimeError::new("Package GUID does not match the expected linker GUID")
            .with_context(&path.display().to_string()));
    }
    let minimum = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.min_version as u16;
    if parts.summary.version < minimum {
        return Err(RuntimeError::new("Package version is too old").with_context(&format!(
            "{}: {} < {minimum}",
            path.display(),
            parts.summary.version
        )));
    }
    let root = if root.is_null() {
        unsafe {
            access.construct_object(
                package_class,
                ptr::null_mut(),
                package_name_index,
                hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.public_flag,
                ptr::null_mut(),
            )?
        }
    } else {
        root
    };
    if root.is_null() {
        return Err(RuntimeError::new("Package root is not initialized"));
    }
    let package_flags = parts.summary.package_flags;
    let linker_class = access.native_class("LinkerLoad")?;
    let linker_name =
        access.intern_str(&format!("Linker_{package_name}"), crate::name_owner::FindName::Add)?;
    let linker = unsafe { access.construct_object(linker_class, root, linker_name, flags, ptr::null_mut())? };
    if let Err(error) = unsafe { initialize_tail(access, linker, parts, authentication) } {
        return Err(unsafe { discard_failed_linker(access, linker, error) });
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    let mode = access.process_mode();
    let constants = &hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
    let context_flags = crate::linker_runtime::load_context_flags(
        mode.is_editor,
        mode.is_client,
        mode.is_server,
        constants.load_edit,
        constants.load_client,
        constants.load_server,
    );
    unsafe {
        (*owner).raw.load_flags = flags;
        (*owner).raw.base.linker_root = root.cast();
        (*owner).raw.base._context_flags = context_flags;
        (*root.cast::<crate::core_records::PackageRecord>()).package_flags = package_flags;
    }
    unsafe {
        initialize_archive_state(linker, context_flags);
    }
    if let Err(error) = build_export_hash(linker) {
        let error = error.with_context(&path.display().to_string());
        return Err(unsafe { discard_failed_linker(access, linker, error) });
    }
    let loading_tail = unsafe { tail_mut_ptr(linker) };
    match loading_tail {
        Ok(tail) => unsafe {
            (*tail).loading = true;
        },
        Err(error) => return Err(unsafe { discard_failed_linker(access, linker, error) }),
    }
    if authentication
        .frozen_package
        .is_some_and(|package| unsafe { (*access.loader_state()).frozen_linkers[package.index()].is_some() })
    {
        return Err(unsafe {
            discard_failed_linker(
                access,
                linker,
                RuntimeError::new("Frozen package already has an active linker"),
            )
        });
    }
    unsafe {
        (&mut *access.loader_state()).linkers.push(linker);
    }
    if let Some(package) = authentication.frozen_package {
        let map = unsafe { (*owner).raw.base.export_map };
        let entry =
            FrozenLinker { linker, exports: map.data.cast::<FObjectExport>(), count: map.num as usize };
        unsafe {
            (*access.loader_state()).frozen_linkers[package.index()] = Some(entry);
        }
    }
    if let Err(error) = access.verify_compiled_catalog_package(linker, root) {
        if let Ok(tail) = unsafe { tail_mut_ptr(linker) } {
            unsafe {
                (*tail).loading = false;
            }
        }
        return Err(unsafe { discard_failed_linker(access, linker, error) });
    }
    if flags & hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.no_verify == 0
        && let Err(error) = verify_linker_imports(access, linker)
    {
        if let Ok(tail) = unsafe { tail_mut_ptr(linker) } {
            unsafe {
                (*tail).loading = false;
            }
        }
        let error = error.with_context(&path.display().to_string());
        return Err(unsafe { discard_failed_linker(access, linker, error) });
    }
    let tail = match unsafe { tail_mut_ptr(linker) } {
        Ok(tail) => tail,
        Err(error) => return Err(unsafe { discard_failed_linker(access, linker, error) }),
    };
    unsafe {
        (*tail).loading = false;
        (*owner).raw.base.success = 1;
    }
    Ok(linker)
}

pub(super) unsafe fn discard_failed_linker(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    error: RuntimeError,
) -> RuntimeError {
    unsafe {
        (*access.loader_state()).forget_frozen_linker(linker);
    }
    let index = unsafe { ptr::read_unaligned(ptr::addr_of!((*linker).index)) };
    if index < 0 || access.object_at(index) != linker {
        return error.with_context("failed linker cleanup: canonical object slot is unavailable");
    }
    let destroy = unsafe { access.destroy_slot(index) };
    let slot_is_linker = access.object_at(index) == linker;
    let teardown_ready = slot_is_linker && unsafe { (*access.storage()).teardown_bucket(index).is_some() };
    let still_registered = unsafe {
        let linkers = &(*access.loader_state()).linkers;
        linkers.contains(&linker)
    };
    let tail_release_safe = if slot_is_linker {
        let owner = linker.cast::<OwnedLinkerLoad>();
        unsafe { !(*owner).initialized || (*owner).tail_release_safe }
    } else {
        false
    };
    let free = if teardown_ready && !still_registered && tail_release_safe {
        Some(unsafe { access.free_slot(index) })
    } else {
        None
    };
    let mut error = error;
    if let Err(cleanup) = destroy {
        error = error.with_context(&format!("linker destruction failed: {cleanup}"));
    }
    if let Some(Err(cleanup)) = free {
        error = error.with_context(&format!("linker storage release failed: {cleanup}"));
    } else if still_registered {
        error = error.with_context("linker storage retained because it remains registered");
    } else if !tail_release_safe {
        error = error.with_context("linker storage retained because export detachment was not verified");
    } else if !teardown_ready {
        error = error.with_context("linker storage release was not safe after teardown");
    }
    error
}
unsafe fn initialize_archive_state(linker: *mut UObject, context_flags: u32) {
    let owner = linker.cast::<OwnedLinkerLoad>();
    let archive = unsafe {
        (ptr::addr_of_mut!((*owner).raw)
            .cast::<u8>()
            .add(hp2_abi::engine::generated::ULinkerLoad::FARCHIVE_OFFSET))
        .cast::<hp2_abi::engine::generated::FArchive>()
    };
    let constants = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
    let file_version = unsafe { (*owner).raw.base.summary.file_version as u32 };
    unsafe {
        (*archive).ar_ver = file_version as u16 as i32;
        (*archive).ar_licensee_ver = (file_version >> 16) as u16 as i32;
        (*archive).ar_is_loading = 1;
        (*archive).ar_is_saving = 0;
        (*archive).ar_is_trans = 0;
        (*archive).ar_is_persistent = 1;
        (*archive).ar_for_edit = if context_flags & constants.load_edit != 0 { 1 } else { 0 };
        (*archive).ar_for_client = if context_flags & constants.load_client != 0 { 1 } else { 0 };
        (*archive).ar_for_server = if context_flags & constants.load_server != 0 { 1 } else { 0 };
        (*archive).ar_is_error = 0;
    }
}
pub(super) fn import_row_from_index(index: i32, diagnostic: &str) -> RuntimeResult<usize> {
    let row = index
        .checked_neg()
        .and_then(|absolute| absolute.checked_sub(1))
        .ok_or_else(|| RuntimeError::new(diagnostic))?;
    usize::try_from(row).map_err(|_| RuntimeError::new(diagnostic))
}

pub(super) fn export_index_from_row(index: i32) -> RuntimeResult<i32> {
    if index < 0 {
        return Err(RuntimeError::new("Invalid source export index"));
    }
    index.checked_add(1).ok_or_else(|| RuntimeError::new("Source export index out of range"))
}
pub(super) fn export_class_key(linker: *mut UObject, export: FObjectExport) -> RuntimeResult<(i32, i32)> {
    let owner = linker.cast::<OwnedLinkerLoad>();
    let class_index = export.class_index;
    if class_index == 0 {
        let constants = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
        return Ok((constants.class_name, constants.core));
    }
    if class_index > 0 {
        let row = usize::try_from(class_index - 1)
            .map_err(|_| RuntimeError::new("Export class index out of range"))?;
        let raw = unsafe { &(*owner).raw.base.export_map };
        if row >= raw.num.max(0) as usize || raw.data.is_null() {
            return Err(RuntimeError::new("Export class index out of range"));
        }
        let class = unsafe { ptr::read_unaligned(raw.data.cast::<FObjectExport>().add(row)) };
        let package = unsafe { (*owner).raw.base.linker_root.cast::<UObject>() };
        let package_name = unsafe { i32::from_ne_bytes((*package).name) };
        return Ok((i32::from_ne_bytes(class.object_name), package_name));
    }
    let row = import_row_from_index(class_index, "Import class index out of range")?;
    let raw = unsafe { &(*owner).raw.base.import_map };
    if row >= raw.num.max(0) as usize || raw.data.is_null() {
        return Err(RuntimeError::new("Import class index out of range"));
    }
    let class = unsafe { ptr::read_unaligned(raw.data.cast::<FObjectImport>().add(row)) };
    let package = if class.package_index == 0 {
        i32::from_ne_bytes(class.class_package)
    } else if class.package_index < 0 {
        let package_row = import_row_from_index(class.package_index, "Import package index out of range")?;
        if package_row >= raw.num.max(0) as usize {
            return Err(RuntimeError::new("Import package index out of range"));
        }
        i32::from_ne_bytes(
            unsafe { ptr::read_unaligned(raw.data.cast::<FObjectImport>().add(package_row)) }.object_name,
        )
    } else {
        let package_row = usize::try_from(class.package_index - 1)
            .map_err(|_| RuntimeError::new("Export package index out of range"))?;
        let exports = unsafe { &(*owner).raw.base.export_map };
        if package_row >= exports.num.max(0) as usize {
            return Err(RuntimeError::new("Export package index out of range"));
        }
        i32::from_ne_bytes(
            unsafe { ptr::read_unaligned(exports.data.cast::<FObjectExport>().add(package_row)) }.object_name,
        )
    };
    Ok((i32::from_ne_bytes(class.object_name), package))
}

/// `ULinkerLoad::Create` searches the export hash with INDEX_NONE, so groups
/// are wildcards but the class/package pair is exact. Hash-chain order matters
/// when several groups export the same name.
///
/// # Safety
/// `linker` is a live initialized owned linker for the duration of the lookup.
pub(crate) unsafe fn find_export_index(
    linker: *mut UObject,
    class_name: i32,
    class_package: i32,
    object_name: i32,
) -> RuntimeResult<Option<usize>> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null LinkerLoad"));
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    // SAFETY: callers pass a live initialized owned linker; the hash and table
    // were built together before it became available to object loads.
    let (exports, mut row) = unsafe {
        let constants = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
        let hash = crate::linker_runtime::hash_names(
            object_name,
            class_name,
            class_package,
            constants.unreal_i,
            constants.unreal_share,
        ) as usize
            & 255;
        ((*owner).raw.base.export_map, (*owner).raw.export_hash[hash])
    };
    for _ in 0..exports.num.max(0) {
        if row == -1 {
            return Ok(None);
        }
        if row < 0 || row >= exports.num || exports.data.is_null() {
            return Err(RuntimeError::new("Export hash index out of range"));
        }
        // SAFETY: the row and backing storage were checked above.
        let export = unsafe { ptr::read_unaligned(exports.data.cast::<FObjectExport>().add(row as usize)) };
        if i32::from_ne_bytes(export.object_name) == object_name
            && export_class_key(linker, export)? == (class_name, class_package)
        {
            return Ok(Some(row as usize));
        }
        row = export._i_hash_next;
    }
    if row != -1 {
        return Err(RuntimeError::new("Cyclic export hash"));
    }
    Ok(None)
}

fn build_export_hash(linker: *mut UObject) -> RuntimeResult<()> {
    let owner = linker.cast::<OwnedLinkerLoad>();
    unsafe {
        (*owner).raw.export_hash.fill(-1);
    }
    let exports = unsafe { (*owner).raw.base.export_map };
    let constants = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS;
    for row in 0..exports.num.max(0) as usize {
        let export_ptr = unsafe { exports.data.cast::<FObjectExport>().add(row) };
        let export = unsafe { ptr::read_unaligned(export_ptr) };
        let (class_name, class_package) = export_class_key(linker, export)?;
        let hash = crate::linker_runtime::hash_names(
            i32::from_ne_bytes(export.object_name),
            class_name,
            class_package,
            constants.unreal_i,
            constants.unreal_share,
        ) as usize
            & 255;
        let index =
            i32::try_from(row).map_err(|_| RuntimeError::new("Export index exceeds linker hash range"))?;
        unsafe {
            ptr::write_unaligned(
                ptr::addr_of_mut!((*export_ptr)._i_hash_next),
                (*owner).raw.export_hash[hash],
            );
            (*owner).raw.export_hash[hash] = index;
        }
    }
    Ok(())
}

pub(super) unsafe fn tail_ptr(linker: *mut UObject) -> RuntimeResult<*const LoaderTail> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null LinkerLoad"));
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    if !unsafe { (*owner).initialized } {
        return Err(RuntimeError::new("LinkerLoad tail is not initialized"));
    }
    Ok(unsafe { (*owner).tail.as_ptr() })
}
pub(super) unsafe fn tail_mut_ptr(linker: *mut UObject) -> RuntimeResult<*mut LoaderTail> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null LinkerLoad"));
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    if !unsafe { (*owner).initialized } {
        return Err(RuntimeError::new("LinkerLoad tail is not initialized"));
    }
    Ok(unsafe { (*owner).tail.as_mut_ptr() })
}
