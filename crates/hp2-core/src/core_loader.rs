//! Rust-owned package linker tails and Core package loading.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::object_archive::{ArchiveFlags, ArchiveMapping, ObjectArchive};
use crate::package_archive::{OwnedPackage, PackageParts};
use crate::package_flow::{self, LoadObjectsOps};
use crate::script_profile::{FrozenPackageId, PackageAuthentication};
use hp2_abi::engine::generated::{
    FGenerationInfo, FLazyLoader, FName, FObjectExport, FObjectImport, TArrayRaw, UClass, ULinkerLoad,
    UObject,
};
use std::alloc::Layout;
use std::cell::OnceCell;
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::ptr;
use std::rc::Rc;

#[path = "core_loader_exports.rs"]
mod exports;
#[path = "core_loader_imports.rs"]
mod imports;
#[path = "core_loader_lazy.rs"]
mod lazy;
#[path = "core_loader_linker.rs"]
mod linker;
#[path = "core_loader_objects.rs"]
mod objects;
#[path = "core_loader_preload.rs"]
mod preload;
#[path = "saved_package_admission.rs"]
mod saved_package_admission;

/// Rust ownership for the canonical linker prefix's raw arrays and source bytes.
/// The vectors below are the sole storage behind `ULinkerLoad`'s actual arrays.
pub(crate) struct LoaderTail {
    bytes: Rc<Vec<u8>>,
    sha256: OnceCell<[u8; 32]>,
    frozen_package: Option<FrozenPackageId>,
    names: Vec<FName>,
    imports: Vec<FObjectImport>,
    exports: Vec<FObjectExport>,
    import_loading: Vec<u8>,
    export_loading: Vec<u8>,
    generations: Vec<FGenerationInfo>,
    filename: Vec<u32>,
    path: Option<PathBuf>,
    loading: bool,
    verified: bool,
    archive_position: usize,
    lazy_loaders: Vec<*mut c_void>,
    lazy_entries: Vec<LazyArrayEntry>,
}
#[derive(Clone, Copy)]
struct LazyArrayEntry {
    loader: *mut c_void,
    array: *mut TArrayRaw,
    saved_archive: *mut *mut c_void,
    saved_position: *mut i32,
    row: usize,
    element_width: usize,
    body: crate::lazy_array::LazyArrayBody,
}

/// Extended Rust-owned linker allocation; the measured native prefix remains first.
#[repr(C)]
pub(crate) struct OwnedLinkerLoad {
    pub(crate) raw: ULinkerLoad,
    tail: MaybeUninit<LoaderTail>,
    initialized: bool,
    tail_release_safe: bool,
}

/// Returns the allocation layout required for every Rust-owned LinkerLoad.
pub(crate) fn allocation_layout() -> Layout {
    Layout::new::<OwnedLinkerLoad>()
}

fn local_name(names: &[FName], index: i32) -> RuntimeResult<i32> {
    let row = usize::try_from(index).map_err(|_| RuntimeError::new("Package name index out of range"))?;
    names.get(row).map(|name| name.index).ok_or_else(|| RuntimeError::new("Package name index out of range"))
}

fn make_tail(
    access: CoreAccess<'_>,
    parts: PackageParts,
    authentication: PackageAuthentication,
) -> RuntimeResult<LoaderTail> {
    let mut names = Vec::with_capacity(parts.names.len());
    for entry in &parts.names {
        let index = access.intern(&entry.text, crate::name_owner::FindName::Add)?;
        let canonical = access.name_at(index);
        if canonical.is_null() {
            return Err(RuntimeError::new("Canonical package name was not published"));
        }
        unsafe {
            (*canonical).flags |= entry.flags;
        }
        names.push(FName { index });
    }
    let mut imports = Vec::with_capacity(parts.imports.len());
    for entry in parts.imports {
        // Generated import records contain integers and nullable pointers.
        let mut import: FObjectImport = unsafe { std::mem::zeroed() };
        import.class_package = local_name(&names, entry.class_package)?.to_ne_bytes();
        import.class_name = local_name(&names, entry.class_name)?.to_ne_bytes();
        import.package_index = entry.package_index;
        import.object_name = local_name(&names, entry.object_name)?.to_ne_bytes();
        import.source_index = -1;
        imports.push(import);
    }
    let mut exports = Vec::with_capacity(parts.exports.len());
    for entry in parts.exports {
        // Zero initialization also initializes the generated record's padding.
        let mut export: FObjectExport = unsafe { std::mem::zeroed() };
        export.class_index = entry.class_index;
        export.super_index = entry.super_index;
        export.package_index = entry.package_index;
        export.object_name = local_name(&names, entry.object_name)?.to_ne_bytes();
        export.object_flags = entry.object_flags;
        export.serial_size = entry.serial_size;
        export.serial_offset = entry.serial_offset;
        export._i_hash_next = -1;
        exports.push(export);
    }
    if names.len() != parts.summary.name_count as usize
        || imports.len() != parts.summary.import_count as usize
        || exports.len() != parts.summary.export_count as usize
    {
        return Err(RuntimeError::new("Linker table count mismatch"));
    }
    let generations = parts
        .summary
        .generations
        .iter()
        .map(|generation| FGenerationInfo {
            export_count: generation.export_count,
            name_count: generation.name_count,
        })
        .collect();
    let mut filename: Vec<u32> = parts
        .path
        .as_ref()
        .map(|path| path.to_string_lossy().chars().map(u32::from).collect())
        .unwrap_or_default();
    filename.push(0);
    let import_loading = vec![0; imports.len()];
    let export_loading = vec![0; exports.len()];
    let sha256 = OnceCell::new();
    if let Some(digest) = authentication.sha256 {
        let _ = sha256.set(digest);
    }
    Ok(LoaderTail {
        bytes: parts.bytes,
        names,
        imports,
        exports,
        import_loading,
        export_loading,
        sha256,
        frozen_package: authentication.frozen_package,
        generations,
        filename,
        path: parts.path,
        loading: false,
        verified: false,
        archive_position: 0,
        lazy_loaders: Vec::new(),
        lazy_entries: Vec::new(),
    })
}

fn array_header<T>(data: *const T, length: usize) -> RuntimeResult<TArrayRaw> {
    let count = i32::try_from(length).map_err(|_| RuntimeError::new("Linker table exceeds array limit"))?;
    Ok(TArrayRaw { data: data.cast_mut().cast(), num: count, max: count })
}

/// Installs canonical raw tables into the Rust tail and native linker prefix.
///
/// # Safety
/// `linker` points to a live, correctly sized `OwnedLinkerLoad` allocation with
/// a zeroed, uninitialized tail. It must be initialized exactly once.
pub(crate) unsafe fn initialize_tail(
    access: CoreAccess<'_>,
    linker: *mut UObject,
    parts: PackageParts,
    authentication: PackageAuthentication,
) -> RuntimeResult<()> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null LinkerLoad allocation"));
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    let summary = &parts.summary;
    let file_version = ((u32::from(summary.licensee_version) << 16) | u32::from(summary.version)) as i32;
    let summary_tag = summary.tag as i32;
    let package_flags = summary.package_flags;
    let name_count = summary.name_count as i32;
    let name_offset = summary.name_offset as i32;
    let export_count = summary.export_count as i32;
    let export_offset = summary.export_offset as i32;
    let import_count = summary.import_count as i32;
    let import_offset = summary.import_offset as i32;
    let guid = summary.guid;
    let tail = make_tail(access, parts, authentication)?;
    let name_map = array_header(tail.names.as_ptr(), tail.names.len())?;
    let import_map = array_header(tail.imports.as_ptr(), tail.imports.len())?;
    let export_map = array_header(tail.exports.as_ptr(), tail.exports.len())?;
    let generations = array_header(tail.generations.as_ptr(), tail.generations.len())?;
    let filename = array_header(tail.filename.as_ptr(), tail.filename.len())?;
    unsafe {
        ptr::addr_of_mut!((*owner).tail).write(MaybeUninit::new(tail));
        ptr::addr_of_mut!((*owner).initialized).write(true);
        ptr::addr_of_mut!((*owner).tail_release_safe).write(false);
        (*owner).raw.lazy_loaders = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
        (*owner).raw.base.name_map = name_map;
        (*owner).raw.base.import_map = import_map;
        (*owner).raw.base.export_map = export_map;
        (*owner).raw.base.filename = filename;
        (*owner).raw.base.summary.tag = summary_tag;
        (*owner).raw.base.summary.file_version = file_version;
        (*owner).raw.base.summary.package_flags = package_flags;
        (*owner).raw.base.summary.name_count = name_count;
        (*owner).raw.base.summary.name_offset = name_offset;
        (*owner).raw.base.summary.export_count = export_count;
        (*owner).raw.base.summary.export_offset = export_offset;
        (*owner).raw.base.summary.import_count = import_count;
        (*owner).raw.base.summary.import_offset = import_offset;
        (*owner).raw.base.summary.guid = guid;
        (*owner).raw.base.summary.generations = generations;
    }
    let _ = access;
    Ok(())
}

/// Explicitly releases linker-owned vectors and shared package bytes before allocation free.
///
/// # Safety
/// The pointer is a live owned LinkerLoad allocation in its destruction phase;
/// no subsequent loader hook may inspect its tail.
pub(crate) unsafe fn destroy_tail(linker: *mut UObject) -> RuntimeResult<()> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null LinkerLoad allocation"));
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    if unsafe { (*owner).initialized && !(*owner).tail_release_safe } {
        return Err(RuntimeError::new("Linker tail cannot be released before export detachment"));
    }
    if unsafe { (*owner).initialized } {
        unsafe {
            ptr::drop_in_place((*owner).tail.as_mut_ptr());
            ptr::addr_of_mut!((*owner).initialized).write(false);
            (*owner).raw.base.name_map = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            (*owner).raw.base.import_map = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            (*owner).raw.base.export_map = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            (*owner).raw.base.filename = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            (*owner).raw.base.summary.generations = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct FrozenLinker {
    linker: *mut UObject,
    exports: *const FObjectExport,
    count: usize,
}

pub(crate) struct LoaderState {
    pub(crate) linkers: Vec<*mut UObject>,
    frozen_linkers: [Option<FrozenLinker>; 11],
    pub(crate) begin_load_count: u32,
    loaded_objects: Vec<*mut UObject>,
    current_loaded: *mut UObject,
    pending_imports: bool,
}

struct BeginLoadScope(*mut LoaderState);

impl BeginLoadScope {
    unsafe fn begin(state: *mut LoaderState) -> Self {
        unsafe {
            (*state).begin_load_count = (*state).begin_load_count.wrapping_add(1);
        }
        Self(state)
    }

    fn complete(self, access: CoreAccess<'_>) -> RuntimeResult<()> {
        let state = self.0;
        drop(self);
        if unsafe { (*state).begin_load_count } == 0 {
            finish_loading(access)?;
        }
        Ok(())
    }
}

impl Drop for BeginLoadScope {
    fn drop(&mut self) {
        unsafe {
            (*self.0).begin_load_count = (*self.0).begin_load_count.wrapping_sub(1);
        }
    }
}

impl LoaderState {
    pub(crate) fn new() -> Self {
        Self {
            linkers: Vec::new(),
            begin_load_count: 0,
            frozen_linkers: [None; 11],
            loaded_objects: Vec::new(),
            current_loaded: ptr::null_mut(),
            pending_imports: false,
        }
    }

    fn forget_frozen_linker(&mut self, linker: *mut UObject) {
        for slot in &mut self.frozen_linkers {
            if slot.is_some_and(|entry| entry.linker == linker) {
                *slot = None;
            }
        }
    }
}

/// Validates an attached frozen export against the authenticated live table.
///
/// # Safety
/// `object` is a live canonical object with the supplied immutable origin.
pub(crate) unsafe fn verify_frozen_export_profile(
    access: CoreAccess<'_>,
    object: *mut UObject,
    package: FrozenPackageId,
    index: i32,
) -> RuntimeResult<()> {
    let linker = unsafe { (*object)._linker }.cast::<UObject>();
    if linker.is_null() {
        return Ok(());
    }
    let cached = unsafe { (*access.loader_state()).frozen_linkers[package.index()] }
        .ok_or_else(|| RuntimeError::new("Frozen export linker is not active"))?;
    let row = usize::try_from(index).map_err(|_| RuntimeError::new("Invalid frozen export index"))?;
    if linker != cached.linker
        || row >= cached.count
        || cached.exports.is_null()
        || unsafe { (*object)._linker_index } != index
    {
        return Err(RuntimeError::new("Frozen export linker identity mismatch"));
    }
    let export = unsafe { cached.exports.add(row) };
    if unsafe { ptr::read_unaligned(ptr::addr_of!((*export)._object)) }.cast::<UObject>() != object {
        return Err(RuntimeError::new("Frozen export row does not own object"));
    }
    Ok(())
}

pub(crate) fn linker_file_size(linker: *mut UObject) -> RuntimeResult<i32> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null LinkerLoad allocation"));
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    if !unsafe { (*owner).initialized } {
        return Err(RuntimeError::new("LinkerLoad tail is not initialized"));
    }
    let size = unsafe { (*owner).tail.assume_init_ref().bytes.len() };
    i32::try_from(size).map_err(|_| RuntimeError::new("Package file is too large"))
}

pub(crate) fn linker_local_name(linker: *mut UObject, index: i32) -> RuntimeResult<i32> {
    if linker.is_null() {
        return Err(RuntimeError::new("Null LinkerLoad allocation"));
    }
    let owner = linker.cast::<OwnedLinkerLoad>();
    if !unsafe { (*owner).initialized } {
        return Err(RuntimeError::new("LinkerLoad tail is not initialized"));
    }
    let names = unsafe { &(*owner).tail.assume_init_ref().names };
    let row = usize::try_from(index).map_err(|_| RuntimeError::new("Package name index out of range"))?;
    names.get(row).map(|name| name.index).ok_or_else(|| RuntimeError::new("Package name index out of range"))
}

/// Completes newly resolved exports only at the outermost load boundary.
pub(crate) fn begin_load(access: CoreAccess<'_>) {
    unsafe {
        let state = access.loader_state();
        (*state).begin_load_count = (*state).begin_load_count.wrapping_add(1);
    }
}

pub(crate) fn end_load(access: CoreAccess<'_>) -> RuntimeResult<()> {
    let state = access.loader_state();
    let count = unsafe { (*state).begin_load_count };
    if count == 0 {
        return Err(RuntimeError::new("EndLoad without matching BeginLoad"));
    }
    unsafe {
        (*state).begin_load_count = count - 1;
    }
    if count == 1 {
        finish_loading(access)?;
    }
    Ok(())
}

///
/// # Safety
/// The callback and its objects belong to this engine-thread capability.
pub(crate) unsafe fn with_load_scope<T>(
    access: CoreAccess<'_>,
    body: impl FnOnce() -> RuntimeResult<T>,
) -> RuntimeResult<T> {
    let scope = unsafe { BeginLoadScope::begin(access.loader_state()) };
    let value = body()?;
    scope.complete(access)?;
    Ok(value)
}

pub(crate) use exports::{create_export, linker_for_root, native_name_for, package_root_and_linker_flags};
pub(crate) use imports::resolve_index;
pub(crate) use lazy::{
    LazyArrayBinding, attach_lazy_array, detach_lazy_array, lazy_archive_position, lazy_array_binding,
    linker_frozen_package, owner_export_identity, serialize_lazy_array_source, set_lazy_archive_position,
};
pub(crate) use linker::{find_export_index, get_package_linker};
pub(crate) use objects::{find_package_root, load_package, open_package, package_path};
pub(crate) use preload::{loader_destroy, loader_serialize, preload, visit_loaded_linkers};

use exports::{create_class_export, export_slot, find_export_row, package_root_and_linker};
use imports::verify_linker_imports;
use lazy::{clear_lazy_loader_fields, linker_archive_pointer, registered_linker, with_registered_tail};
use linker::{
    discard_failed_linker, export_class_key, export_index_from_row, get_package_linker_body,
    import_row_from_index, tail_mut_ptr, tail_ptr,
};
use objects::finish_loading;

struct LinkerMapping<'a> {
    access: CoreAccess<'a>,
    linker: *mut UObject,
}
