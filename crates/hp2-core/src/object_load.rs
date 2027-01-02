//! Direct Rust selection and loading for canonical package objects and classes.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::core_loader::{self, linker_for_root, native_name_for, package_path, preload};
use crate::name_owner::FindName;
use hp2_abi::engine::generated::{FPackageInfo, UClass, UObject, UPackageMap};
use std::ffi::c_void;
use std::path::Path;
use std::ptr;

unsafe extern "C" fn sandbox_package_len(map: *mut c_void) -> i32 {
    if map.is_null() {
        return -1;
    }
    unsafe { ptr::addr_of!((*map.cast::<crate::core_records::PackageMapRecord>()).list).read_unaligned().num }
}
unsafe extern "C" fn sandbox_package_at(map: *mut c_void, index: i32, out: *mut *mut c_void) -> i32 {
    if map.is_null() || out.is_null() || index < 0 {
        return 1;
    }
    let list = unsafe {
        ptr::addr_of!((*map.cast::<crate::core_records::PackageMapRecord>()).list).read_unaligned()
    };
    if list.num < 0 || list.max < list.num || (list.num > 0 && list.data.is_null()) || index >= list.num {
        return 1;
    }
    unsafe { out.write(list.data.cast::<FPackageInfo>().add(index as usize).cast()) };
    0
}
unsafe extern "C" fn sandbox_package_parent(package: *mut c_void) -> *mut c_void {
    if package.is_null() {
        ptr::null_mut()
    } else {
        unsafe { ptr::addr_of!((*package.cast::<FPackageInfo>()).parent).read_unaligned() }
    }
}
unsafe extern "C" fn sandbox_unused_object_linker(_: *mut c_void) -> *mut c_void {
    ptr::null_mut()
}
unsafe extern "C" fn sandbox_unused_object_index(_: *mut c_void) -> i32 {
    -1
}
unsafe extern "C" fn sandbox_unused_find_linker(_: *mut c_void, _: *mut c_void, _: *mut *const i32) -> i32 {
    1
}
unsafe extern "C" fn sandbox_unused_package_count(_: *mut c_void) -> i32 {
    0
}
unsafe extern "C" fn sandbox_unused_package_base(_: *mut c_void) -> i32 {
    0
}
unsafe extern "C" fn sandbox_unused_export(_: *mut c_void, _: i32, _: *mut *mut c_void) -> i32 {
    1
}
static PACKAGE_MAP_SERVICES: crate::package_map::Hp2PackageMapServices =
    crate::package_map::Hp2PackageMapServices {
        object_linker: sandbox_unused_object_linker,
        object_linker_index: sandbox_unused_object_index,
        find_linker: sandbox_unused_find_linker,
        package_len: sandbox_package_len,
        package_at: sandbox_package_at,
        package_parent: sandbox_package_parent,
        package_object_count: sandbox_unused_package_count,
        package_object_base: sandbox_unused_package_base,
        export_object: sandbox_unused_export,
    };

fn sandbox_supports_package(
    access: CoreAccess<'_>,
    map: *mut UPackageMap,
    outer: *mut UObject,
) -> RuntimeResult<bool> {
    if map.is_null() {
        return Ok(true);
    }
    let list = unsafe {
        ptr::addr_of!((*map.cast::<crate::core_records::PackageMapRecord>()).list).read_unaligned()
    };
    if list.num < 0 || list.max < list.num || (list.num > 0 && list.data.is_null()) {
        return Err(RuntimeError::new("Invalid PackageMap sandbox list"));
    }
    let supported =
        unsafe { crate::package_map::supports_package(map.cast(), outer.cast(), &PACKAGE_MAP_SERVICES) }
            .map(|result| result != 0)
            .map_err(|code| RuntimeError::new(&format!("Unable to check PackageMap sandbox ({code})")))?;
    if !supported {
        let package_name = access.name_text(i32::from_ne_bytes(unsafe { (*outer).name }))?;
        let message = core_error(access, crate::lit!("Sandbox"), &[&package_name])?;
        let category = access.intern_str("Log", crate::name_owner::FindName::Add)?;
        access.emit_log(category, &message)?;
    }
    Ok(supported)
}

/// Loads an object by name through canonical outer lookup and package exports.
///
/// # Safety
/// `class` and `outer` are null or live canonical objects in the same Core owner.
/// With `LOAD_Verify`, a linker hit returns the non-dereferenceable all-ones
/// existence sentinel instead of an object, matching `ULinkerLoad::Create`.
pub(crate) unsafe fn static_load_object(
    access: CoreAccess<'_>,
    class: *mut UClass,
    outer: *mut UObject,
    name: &[u32],
    flags: u32,
) -> RuntimeResult<*mut UObject> {
    uncaught(unsafe {
        static_load_object_with_sandbox(access, class, outer, name, flags, None, ptr::null_mut())?
    })
}

/// `UObject::StaticLoadObject`: the load runs in its own load scope, then the `catch`
/// reports a thrown failure after `EndLoad`. `Err` in the inner result is the error
/// rethrown under `LOAD_Throw`.
unsafe fn static_load_object_with_sandbox(
    access: CoreAccess<'_>,
    class: *mut UClass,
    outer: *mut UObject,
    name: &[u32],
    flags: u32,
    filename: Option<&[u32]>,
    sandbox: *mut UPackageMap,
) -> RuntimeResult<Result<*mut UObject, Vec<u32>>> {
    let loaded = unsafe {
        core_loader::with_load_scope(access, || {
            load_object(access, class, outer, name, flags, filename, sandbox)
        })?
    };
    let failure = match loaded {
        Ok(object) => return Ok(Ok(object)),
        Err(failure) => failure,
    };
    let mut failure = failure;
    // Core initializes GObjPackageRemap with this single mapping. Retry after
    // EndLoad, with NoRemap set, before reporting the original caught error.
    if !failure.outer.is_null()
        && flags & LOAD_NO_REMAP == 0
        && filename.is_none()
        && i32::from_ne_bytes(unsafe { (*failure.outer).name })
            == access.intern(crate::lit!("UnrealI"), FindName::Find)?
    {
        failure.outer = create_package(access, ptr::null_mut(), &crate::lit!("UnrealShare")[..11])?;
        match unsafe {
            static_load_object_with_sandbox(
                access,
                class,
                failure.outer,
                &failure.name,
                flags | LOAD_NO_REMAP,
                None,
                sandbox,
            )?
        } {
            Ok(object) if !object.is_null() => return Ok(Ok(object)),
            Err(error) => return Ok(Err(error)),
            Ok(_) => {}
        }
    }
    let class_name = object_name(access, class.cast())?;
    let outer_name = object_name(access, failure.outer)?;
    let message = core_error(
        access,
        crate::lit!("FailedLoadObject"),
        &[&class_name, &outer_name, &failure.name, &failure.error],
    )?;
    Ok(if safe_load_error(access, flags, &message)? { Err(failure.error) } else { Ok(ptr::null_mut()) })
}

/// The `try` body of `StaticLoadObject`; `Err` in the inner result is a thrown load failure.
unsafe fn load_object(
    access: CoreAccess<'_>,
    class: *mut UClass,
    outer: *mut UObject,
    name: &[u32],
    flags: u32,
    filename: Option<&[u32]>,
    sandbox: *mut UPackageMap,
) -> RuntimeResult<Result<*mut UObject, LoadFailure>> {
    let Some(resolved) = crate::core_reflection::resolve_configured_load_name(access, name)? else {
        // ResolveName throws before it changes InOuter or InName.
        let original = name.split(|unit| *unit == 0).next().unwrap_or_default();
        let error = core_error(access, crate::lit!("ConfigNotFound"), &[original])?;
        return Ok(Err(LoadFailure { error, outer, name: original.to_vec() }));
    };
    let text = resolved.as_ref();
    let target_outer = top_level(create_name_packages(access, outer, text)?);
    let segment = last_segment(text);
    let mut linker = ptr::null_mut();
    if flags & LOAD_DISALLOW_FILES == 0 {
        if let Some(found) = linker_for_root(access, target_outer) {
            linker = found;
        } else if let Some(filename) = filename {
            let path = crate::native_path::path_from_units(filename)?;
            linker = unsafe { core_loader::get_package_linker(access, &path, flags, target_outer, None)? };
        } else if target_outer.is_null() {
            let error = core_error(access, crate::lit!("PackageResolveFailed"), &[])?;
            return package_linker_failure(access, flags, crate::lit!("NULL"), error, target_outer, segment);
        } else {
            let package_name = object_name(access, target_outer)?;
            linker = match get_package_linker_file(access, &package_name, flags, target_outer)? {
                Some(linker) => linker,
                // LOAD_AllowDll permits a native package with no package file.
                None if access.has_loaded_native_module(target_outer) => ptr::null_mut(),
                None => return package_not_found(access, flags, target_outer, segment),
            };
        }
        if !sandbox.is_null()
            && !target_outer.is_null()
            && !sandbox_supports_package(access, sandbox, target_outer)?
        {
            // GetPackageLinker rejects the file, not an already existing object.
            linker = ptr::null_mut();
        }
    }

    let name_index = access.intern(segment, FindName::Add)?;
    if !linker.is_null() && !class.is_null() {
        // SAFETY: the class and its package are canonical records, as required
        // by the load entry point. Match metadata without loading other classes.
        let (class_name, class_package) = unsafe {
            let object = class.cast::<UObject>();
            let package = (*object).outer.cast::<UObject>();
            if package.is_null() {
                return Err(RuntimeError::new("Object class has no package"));
            }
            (i32::from_ne_bytes((*object).name), i32::from_ne_bytes((*package).name))
        };
        // SAFETY: this is the live initialized linker selected above.
        let mut row =
            unsafe { core_loader::find_export_index(linker, class_name, class_package, name_index)? };
        if row.is_none() && class_name == access.intern(crate::lit!("Mesh"), FindName::Find)? {
            let lod_mesh = access.intern(crate::lit!("LodMesh"), FindName::Add)?;
            // SAFETY: the alias uses the same live initialized linker.
            row = unsafe { core_loader::find_export_index(linker, lod_mesh, class_package, name_index)? };
        }
        if let Some(row) = row {
            if flags & LOAD_VERIFY != 0 {
                return Ok(Ok(usize::MAX as *mut UObject));
            }
            // SAFETY: the row came from this initialized linker's export hash.
            let object = unsafe { core_loader::create_export(access, linker, row)? };
            unsafe {
                preload(access, object)?;
            }
            return Ok(Ok(object));
        }
    }
    // StaticFindObject's default is IsA, not ExactClass. A rejected sandbox
    // linker still permits this lookup, without preloading through that file.
    let found = unsafe { access.find_object(class, target_outer, name_index, false) };
    if !found.is_null() {
        return Ok(Ok(found));
    }
    not_found(access, class, target_outer, segment)
}

fn get_package_linker_file(
    access: CoreAccess<'_>,
    name: &[u32],
    flags: u32,
    outer: *mut UObject,
) -> RuntimeResult<Option<*mut UObject>> {
    let Some(path) = package_path(access, Path::new(&native_name_for(name)))? else {
        return Ok(None);
    };
    let linker = unsafe { core_loader::get_package_linker(access, &path, flags, outer, None) }
        .map_err(|error| error.with_context("UObject::GetPackageLinker"))?;
    if linker.is_null() {
        return Err(RuntimeError::new("Package loader returned a null linker"));
    }
    Ok(Some(linker))
}

/// Loads a class export and checks its reflected ancestry against `base`.
///
/// # Safety
/// `base` and `outer` are null or live canonical objects in the same Core owner.
/// `flags` must not contain `LOAD_Verify`: its existence sentinel is not a
/// class object on which an ancestry check can be performed.
pub(crate) unsafe fn static_load_class(
    access: CoreAccess<'_>,
    base: *mut UClass,
    outer: *mut UObject,
    name: &[u32],
    flags: u32,
) -> RuntimeResult<*mut UClass> {
    uncaught(unsafe { static_load_class_with_sandbox(access, base, outer, name, flags, ptr::null_mut())? })
}

/// `UObject::StaticLoadClass`: loads with `LOAD_Throw`, so a failure is reported once by
/// the object load and again, as the bare error, by this function's own `catch`.
unsafe fn static_load_class_with_sandbox(
    access: CoreAccess<'_>,
    base: *mut UClass,
    outer: *mut UObject,
    name: &[u32],
    flags: u32,
    sandbox: *mut UPackageMap,
) -> RuntimeResult<Result<*mut UClass, Vec<u32>>> {
    let class_meta = access.native_class("Class")?;
    let class_context = static_class_context(access, class_meta.cast(), outer, name)?;
    let loaded = unsafe {
        static_load_object_with_sandbox(
            access,
            class_meta.cast(),
            outer,
            name,
            flags | LOAD_THROW,
            None,
            sandbox,
        )
    }
    .map_err(|error| {
        error
            .with_context("UObject::StaticLoadObject")
            .with_context(&class_context)
            .with_context("UObject::StaticLoadClass")
    })?;
    let class = match loaded {
        Ok(object) => object.cast::<UClass>(),
        Err(error) => {
            return Ok(if safe_load_error(access, flags, &error)? {
                Err(error)
            } else {
                Ok(ptr::null_mut())
            });
        }
    };
    if !base.is_null()
        && !class.is_null()
        && !unsafe { crate::object_model::is_child_of(class.cast(), base.cast()) }
    {
        let full_name = |class: *mut UClass| -> RuntimeResult<Vec<u32>> {
            let mut name = object_name(access, class_meta.cast())?;
            name.push(u32::from(' '));
            name.extend(object_path_name(access, class.cast())?);
            Ok(name)
        };
        // Retail Core.int has three placeholders, but the original passes two
        // arguments. Keep the defined arguments; never read an absent vararg.
        let error = core_error(
            access,
            crate::lit!("LoadClassMismatch"),
            &[&full_name(class)?, &full_name(base)?, &[]],
        )?;
        return Ok(if safe_load_error(access, flags, &error)? { Err(error) } else { Ok(ptr::null_mut()) });
    }
    Ok(Ok(class))
}

fn static_class_context(
    access: CoreAccess<'_>,
    object_class: *mut UClass,
    outer: *mut UObject,
    name: &[u32],
) -> RuntimeResult<String> {
    let object_class = object_class.cast::<UObject>();
    let class_name_index = i32::from_ne_bytes(unsafe { (*object_class).name });
    let class_name = access.name_text(class_name_index)?;
    let class_package = unsafe { (*object_class).outer.cast::<UObject>() };
    let class_name: String = if class_package.is_null() {
        class_name.into_iter().filter_map(char::from_u32).collect()
    } else {
        let package_index = i32::from_ne_bytes(unsafe { (*class_package).name });
        let package_name: String =
            access.name_text(package_index)?.into_iter().filter_map(char::from_u32).collect();
        format!("{package_name}.{}", class_name.into_iter().filter_map(char::from_u32).collect::<String>())
    };
    let outer_name = if outer.is_null() {
        "NULL".to_owned()
    } else {
        let index = i32::from_ne_bytes(unsafe { (*outer).name });
        access.name_text(index)?.into_iter().filter_map(char::from_u32).collect()
    };
    let object_name = native_name_for(name);
    Ok(format!("({class_name} {object_name} {outer_name})"))
}

const LOAD_NO_FAIL: u32 = 0x0001;
const LOAD_NO_WARN: u32 = 0x0002;
const LOAD_THROW: u32 = 0x0008;
const LOAD_VERIFY: u32 = 0x0010;
const LOAD_DISALLOW_FILES: u32 = 0x0040;
const LOAD_QUIET: u32 = 0x2000;
const LOAD_NO_REMAP: u32 = 0x4000;

/// An error `StaticLoadObject`'s `try` threw, with the outer and object name its `catch` reports.
struct LoadFailure {
    error: Vec<u32>,
    outer: *mut UObject,
    name: Vec<u32>,
}

/// `UObject::SafeLoadError`, run by a loader `catch`. Strict mode makes every load failure
/// fatal. Returns whether `LOAD_Throw` rethrows the caught error to an enclosing loader.
fn safe_load_error(access: CoreAccess<'_>, flags: u32, message: &[u32]) -> RuntimeResult<bool> {
    let flags = if access.is_strict() { LOAD_NO_FAIL } else { flags };
    if flags & LOAD_QUIET == 0 {
        access.emit_warning(message)?;
    }
    if flags & LOAD_THROW != 0 {
        return Ok(true);
    }
    if flags & LOAD_NO_FAIL != 0 {
        return Err(RuntimeError::from_utf32(message.to_vec()));
    }
    if flags & LOAD_NO_WARN == 0 {
        // GWarn->Logf: the game's feedback context echoes the text as a Log line.
        let category = access.intern_str("Log", FindName::Add)?;
        access.emit_log(category, message)?;
    }
    Ok(false)
}

/// An error rethrown under the caller's own `LOAD_Throw` with no enclosing loader `catch`.
fn uncaught<T>(result: Result<T, Vec<u32>>) -> RuntimeResult<T> {
    result.map_err(RuntimeError::from_utf32)
}

/// Formats a `Core.int` `[Errors]` entry, substituting `args` for its `%s` markers in order.
fn core_error(access: CoreAccess<'_>, key: &[u32], args: &[&[u32]]) -> RuntimeResult<Vec<u32>> {
    let format = access.localize_text(crate::lit!("Errors"), key, Some(crate::lit!("Core")), None, false)?;
    let format = &format[..format.iter().position(|&unit| unit == 0).unwrap_or(format.len())];
    let mut args = args.iter();
    let mut message = Vec::with_capacity(format.len());
    let mut index = 0;
    while index < format.len() {
        if format.get(index..index + 2) == Some(&[u32::from(b'%'), u32::from(b's')]) {
            if let Some(arg) = args.next() {
                message.extend(arg.iter().copied().take_while(|&unit| unit != 0));
            }
            index += 2;
        } else {
            message.push(format[index]);
            index += 1;
        }
    }
    Ok(message)
}

/// `GetName()`, or `None` for a null object, as the loader messages print it.
fn object_name(access: CoreAccess<'_>, object: *mut UObject) -> RuntimeResult<Vec<u32>> {
    if object.is_null() {
        return Ok(crate::lit!("None")[..4].to_vec());
    }
    let mut name = access.name_text(i32::from_ne_bytes(unsafe { (*object).name }))?;
    name.truncate(name.iter().position(|&unit| unit == 0).unwrap_or(name.len()));
    Ok(name)
}

/// `GetPathName()`: outer names joined by dots, or `None` for a null object.
fn object_path_name(access: CoreAccess<'_>, object: *mut UObject) -> RuntimeResult<Vec<u32>> {
    let mut path = object_name(access, object)?;
    let mut cursor = if object.is_null() { object } else { unsafe { (*object).outer.cast::<UObject>() } };
    while !cursor.is_null() {
        let mut outer = object_name(access, cursor)?;
        outer.push(u32::from('.'));
        outer.append(&mut path);
        path = outer;
        cursor = unsafe { (*cursor).outer.cast::<UObject>() };
    }
    Ok(path)
}

/// `CreatePackage`: package-class lookup, so a class with the same name is not
/// mistaken for a package group.
fn create_package(
    access: CoreAccess<'_>,
    outer: *mut UObject,
    segment: &[u32],
) -> RuntimeResult<*mut UObject> {
    let package_class = access.native_class("Core.Package")?;
    let name = access.intern(segment, FindName::Add)?;
    let package = unsafe { access.find_object(package_class, outer, name, false) };
    if !package.is_null() {
        return Ok(package);
    }
    unsafe {
        access.construct_object(
            package_class,
            outer,
            name,
            hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.public_flag,
            ptr::null_mut(),
        )
    }
}

/// Resolve every dotted prefix before opening the file. StaticLoadObject then
/// normalizes this result to its top-level package, even for DisallowFiles.
fn create_name_packages(
    access: CoreAccess<'_>,
    mut outer: *mut UObject,
    text: &[u32],
) -> RuntimeResult<*mut UObject> {
    if let Some(dot) = text.iter().rposition(|unit| *unit == u32::from('.')) {
        for segment in text[..dot].split(|unit| *unit == u32::from('.')) {
            if segment.is_empty() {
                return Err(RuntimeError::new("Package name is empty"));
            }
            outer = create_package(access, outer, segment)?;
        }
    }
    Ok(outer)
}

fn top_level(mut object: *mut UObject) -> *mut UObject {
    while !object.is_null() {
        let parent = unsafe { (*object).outer.cast::<UObject>() };
        if parent.is_null() {
            break;
        }
        object = parent;
    }
    object
}

/// ResolveName leaves only the text after the last dot as InName.
fn last_segment(text: &[u32]) -> &[u32] {
    text.rsplit(|unit| *unit == u32::from('.')).next().unwrap_or(text)
}

/// `GetPackageLinker`'s `catch`: reports the failure, then rethrows it under the
/// `LOAD_Throw` that `StaticLoadObject` always adds.
fn package_linker_failure(
    access: CoreAccess<'_>,
    flags: u32,
    linker_name: &[u32],
    error: Vec<u32>,
    outer: *mut UObject,
    text: &[u32],
) -> RuntimeResult<Result<*mut UObject, LoadFailure>> {
    let message = core_error(access, crate::lit!("FailedLoad"), &[linker_name, &error])?;
    safe_load_error(access, flags | LOAD_THROW, &message)?;
    Ok(Err(LoadFailure { error, outer, name: last_segment(text).to_vec() }))
}

fn package_not_found(
    access: CoreAccess<'_>,
    flags: u32,
    outer: *mut UObject,
    text: &[u32],
) -> RuntimeResult<Result<*mut UObject, LoadFailure>> {
    let package = object_name(access, outer)?;
    let error = core_error(access, crate::lit!("PackageNotFound"), &[&package])?;
    package_linker_failure(access, flags, &package, error, outer, text)
}

/// The failure `StaticLoadObject` throws when neither its linker nor the object table has
/// `text`, reported against the outer ResolveName produced.
fn not_found(
    access: CoreAccess<'_>,
    class: *mut UClass,
    outer: *mut UObject,
    text: &[u32],
) -> RuntimeResult<Result<*mut UObject, LoadFailure>> {
    let outer_name = object_path_name(access, outer)?;
    let class_name = object_name(access, class.cast())?;
    let error =
        core_error(access, crate::lit!("ObjectNotFound"), &[&class_name, &outer_name, last_segment(text)])?;
    Ok(Err(LoadFailure { error, outer, name: text.to_vec() }))
}

impl CoreAccess<'_> {
    /// Loads a reflected object using canonical lookup and its package's export map.
    ///
    /// # Safety
    /// `class` and `outer` are null or live canonical objects in this Core owner.
    pub unsafe fn static_load_object(
        self,
        class: *mut UClass,
        outer: *mut UObject,
        name: &[u32],
        flags: u32,
    ) -> RuntimeResult<*mut UObject> {
        unsafe { static_load_object(self, class, outer, name, flags) }
            .map_err(|error| error.with_context("UObject::StaticLoadObject"))
    }

    /// Loads an object using the explicit source filename independently of its object name.
    ///
    /// # Safety
    /// `class` and `outer` are null or live canonical objects in this Core owner.
    pub unsafe fn static_load_object_from_file(
        self,
        class: *mut UClass,
        outer: *mut UObject,
        name: &[u32],
        filename: &[u32],
        flags: u32,
    ) -> RuntimeResult<*mut UObject> {
        unsafe {
            static_load_object_with_sandbox(self, class, outer, name, flags, Some(filename), ptr::null_mut())
        }
        .and_then(uncaught)
        .map_err(|error| error.with_context("UObject::StaticLoadObject"))
    }

    /// Loads a class export and verifies that it derives from the requested base.
    ///
    /// # Safety
    /// `base` and `outer` are null or live canonical objects in this Core owner.
    pub unsafe fn static_load_class(
        self,
        base: *mut UClass,
        outer: *mut UObject,
        name: &[u32],
        flags: u32,
    ) -> RuntimeResult<*mut UClass> {
        unsafe { static_load_class(self, base, outer, name, flags) }
    }
    /// Loads a reflected class through a canonical UPackageMap sandbox.
    ///
    /// # Safety
    /// All objects, package-map entries, and the name are live in this Core owner.
    pub unsafe fn static_load_class_with_package_map(
        self,
        base: *mut UClass,
        outer: *mut UObject,
        name: &[u32],
        flags: u32,
        sandbox: *mut UPackageMap,
    ) -> RuntimeResult<*mut UClass> {
        uncaught(unsafe { static_load_class_with_sandbox(self, base, outer, name, flags, sandbox)? })
    }
}
