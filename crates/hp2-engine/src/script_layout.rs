//! Offline discovery of package metadata for the script layout report.

use hp2_core::core_access::{RuntimeError, RuntimeResult};
use hp2_core::package_archive::OwnedPackage;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const PACKAGE_MAGIC: [u8; 4] = 0x9e2a_83c1u32.to_le_bytes();

/// Visits every magic-bearing file under an explicit data root in path order.
///
/// Package tables are parsed by the canonical Core archive, not by this walker.
/// Links are rejected rather than silently omitting assets or escaping the root.
///
/// # Errors
/// Returns the first filesystem, package parsing, or visitor error.
pub(crate) fn visit_packages(
    root: &Path,
    mut visit: impl FnMut(&Path, &OwnedPackage) -> RuntimeResult<()>,
) -> RuntimeResult<()> {
    fn walk(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> RuntimeResult<()> {
        let entries = fs::read_dir(dir).map_err(|error| {
            RuntimeError::new("cannot enumerate data root")
                .with_context(&format!("{}: {error}", dir.display()))
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                RuntimeError::new("cannot read directory entry")
                    .with_context(&format!("{}: {error}", dir.display()))
            })?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|error| {
                RuntimeError::new("cannot inspect data-root entry")
                    .with_context(&format!("{}: {error}", path.display()))
            })?;
            if kind.is_symlink() {
                return Err(RuntimeError::new("symbolic link in data root cannot be inventoried safely")
                    .with_context(&path.display().to_string()));
            }
            if kind.is_dir() {
                walk(root, &path, files)?;
            } else if kind.is_file() {
                files.push(
                    path.strip_prefix(root)
                        .map_err(|_| RuntimeError::new("data-root entry escaped root"))?
                        .to_path_buf(),
                );
            } else {
                return Err(RuntimeError::new("unsupported data-root entry")
                    .with_context(&path.display().to_string()));
            }
        }
        Ok(())
    }

    let mut files = Vec::new();
    walk(root, root, &mut files)?;
    files.sort();
    for relative in files {
        let path = root.join(&relative);
        let mut file = File::open(&path).map_err(|error| {
            RuntimeError::new("cannot open data-root file")
                .with_context(&format!("{}: {error}", path.display()))
        })?;
        let mut magic = [0u8; 4];
        match file.read_exact(&mut magic) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => continue,
            Err(error) => {
                return Err(RuntimeError::new("cannot read data-root file")
                    .with_context(&format!("{}: {error}", path.display())));
            }
        }
        if magic != PACKAGE_MAGIC {
            continue;
        }
        let package = OwnedPackage::open(&path)?;
        visit(&relative, &package)?;
    }
    Ok(())
}

/// Identifies a class declaration from the serialized export's class reference.
///
/// # Errors
/// Returns an error when the class reference or its outer/name chain is malformed.
pub(crate) fn is_class_export(package: &OwnedPackage, export_index: usize) -> RuntimeResult<bool> {
    use hp2_core::package_archive::PackageObjectRef;

    let export = package
        .exports()
        .get(export_index)
        .ok_or_else(|| RuntimeError::new("class export index out of range"))?;
    let (outer, name) = match package.resolve_object_index(export.class_index)? {
        PackageObjectRef::Null => return Ok(true),
        PackageObjectRef::Import(index) => {
            let class = &package.imports()[index];
            (class.package_index, class.object_name)
        }
        PackageObjectRef::Export(index) => {
            let class = &package.exports()[index];
            (class.package_index, class.object_name)
        }
    };
    let path = package.object_path(outer, name)?;
    let core: Vec<u32> = "Core".chars().map(u32::from).collect();
    let class: Vec<u32> = "Class".chars().map(u32::from).collect();
    Ok(path.as_slice() == [core.as_slice(), class.as_slice()])
}

/// A class declaration located in an original package export table.
pub(crate) struct ClassExport {
    pub(crate) package_path: PathBuf,
    pub(crate) package_sha256: String,
    pub(crate) export_index: usize,
    pub(crate) identity: Vec<u32>,
}

/// Inventories class exports without applying file-extension or package allowlists.
///
/// # Errors
/// Reports malformed names, paths, or package references rather than guessing.
pub(crate) fn discover_classes(root: &Path) -> RuntimeResult<Vec<ClassExport>> {
    let mut classes = Vec::new();
    visit_packages(root, |path, package| {
        let mut digest = None;
        for (index, export) in package.exports().iter().enumerate() {
            if !is_class_export(package, index)? {
                continue;
            }
            let package_name = path.file_stem().and_then(|name| name.to_str()).ok_or_else(|| {
                RuntimeError::new("package name is not valid Unicode")
                    .with_context(&path.display().to_string())
            })?;
            let mut identity: Vec<u32> = package_name.chars().map(u32::from).collect();
            for component in package.object_path(export.package_index, export.object_name)? {
                identity.push(u32::from('.'));
                identity.extend_from_slice(component);
            }
            let digest = digest.get_or_insert_with(|| package_digest(package.bytes()));
            classes.push(ClassExport {
                package_path: path.to_path_buf(),
                package_sha256: digest.clone(),
                export_index: index,
                identity,
            });
        }
        Ok(())
    })?;
    Ok(classes)
}

fn package_digest(bytes: &[u8]) -> String {
    use hp2_core::sha256::{self, Sha256Context};
    use std::fmt::Write as _;
    use std::mem::MaybeUninit;

    // SAFETY: all members of the context are integers or integer arrays.
    let mut context = unsafe { MaybeUninit::<Sha256Context>::zeroed().assume_init() };
    // SAFETY: chunks are live and disjoint from the writable hash context.
    unsafe {
        sha256::init(&mut context);
        for chunk in bytes.chunks(65536) {
            sha256::update(&mut context, chunk.as_ptr(), chunk.len() as u32);
        }
    }
    let mut digest = [0u8; 32];
    // SAFETY: digest has the required 32 bytes and context remains live.
    unsafe { sha256::final_digest(digest.as_mut_ptr(), &mut context) };
    let mut text = String::with_capacity(64);
    for byte in digest {
        let _ = write!(text, "{byte:02x}");
    }
    text
}
enum LayoutVisit<'a> {
    Class(&'a ClassExport, *mut hp2_abi::engine::generated::UClass),
    Types,
}

/// Visits discovered declarations after canonical loading in one metadata-only owner.
///
/// # Errors
/// Returns initialization, loading, visitor, or ordered teardown failures.
fn visit_loaded_classes(
    root: &Path,
    classes: &[ClassExport],
    config: &Path,
    mut visit: impl FnMut(hp2_core::core_access::CoreAccess<'_>, LayoutVisit<'_>) -> RuntimeResult<()>,
) -> RuntimeResult<()> {
    use hp2_core::core_access::{CoreAccess, CoreOptions};
    use std::collections::HashMap;
    use std::fmt::Write as _;
    use std::ptr;

    fn output(access: CoreAccess<'_>, category: i32, text: &[u32]) -> RuntimeResult<()> {
        access.write_log_record(&access.name_text(category)?, text)
    }

    let root = fs::canonicalize(root).map_err(|error| {
        RuntimeError::new("cannot resolve data root").with_context(&format!("{}: {error}", root.display()))
    })?;
    if root.to_str().is_none() {
        return Err(RuntimeError::new("canonical data root is not valid Unicode"));
    }
    let owner = crate::core_owner::EngineOwner::new_metadata_only(CoreOptions {
        content_profile: None,
        system_ini: config.join("Default.ini"),
        user_ini: config.join("DefUser.ini"),
        data_root: root.clone(),
        command_line: Vec::new(),
        output,
        log_file: None,
    })?;
    let result = (|| {
        let access = owner.access();
        access.set_no_gc(1);
        access.set_process_mode(hp2_core::core_access::CoreProcessMode {
            is_client: true,
            is_server: true,
            is_editor: true,
            is_scriptable: false,
            lazy_load: false,
        });
        let base = access.native_class("Core.Object")?;
        let mut loaded = HashMap::new();
        for item in classes {
            let linker = if let Some(&linker) = loaded.get(&item.package_path) {
                linker
            } else {
                let path = root.join(&item.package_path);
                if path.to_str().is_none() {
                    return Err(RuntimeError::new("package path is not valid Unicode")
                        .with_context(&path.display().to_string()));
                }
                // SAFETY: the metadata-only owner is live and path is a parsed package.
                let linker = unsafe { access.get_package_linker(&path, 1, ptr::null_mut(), None)? };
                let actual = fs::canonicalize(access.linker_package_path(linker)?).map_err(|error| {
                    RuntimeError::new("cannot resolve loaded package path").with_context(&error.to_string())
                })?;
                if actual != path {
                    return Err(RuntimeError::new("loaded package path differs from inventoried path")
                        .with_context(&format!("expected {} got {}", path.display(), actual.display())));
                }
                let digest = access.linker_package_sha256(linker)?;
                let mut hex = String::with_capacity(64);
                for byte in digest {
                    let _ = write!(hex, "{byte:02x}");
                }
                if hex != item.package_sha256 {
                    return Err(RuntimeError::new("loaded package digest differs from inventoried package")
                        .with_context(&path.display().to_string()));
                }
                loaded.insert(item.package_path.clone(), linker);
                linker
            };
            // SAFETY: the base class belongs to this owner and all package
            // identities were taken from validated canonical archive tables.
            let class = unsafe { access.static_load_class(base, ptr::null_mut(), &item.identity, 1)? };
            if class.is_null() {
                return Err(RuntimeError::new("class export did not resolve")
                    .with_utf32_context(item.identity.clone()));
            }
            // SAFETY: the returned class is live in this owner; root it before
            // any visitor callback or subsequent package load can reenter.
            unsafe {
                access.add_root(class.cast());
            }
            // SAFETY: the rooted class has the canonical UObject prefix.
            let (actual_linker, row) = unsafe {
                let object = class.cast::<hp2_abi::engine::generated::UObject>();
                ((*object)._linker, (*object)._linker_index)
            };
            if actual_linker != linker.cast() || usize::try_from(row).ok() != Some(item.export_index) {
                return Err(RuntimeError::new("loaded class linker/export index differs from inventory")
                    .with_utf32_context(item.identity.clone())
                    .with_context(&format!("expected export {}, got {row}", item.export_index)));
            }
            visit(access, LayoutVisit::Class(item, class))?;
        }
        visit(access, LayoutVisit::Types)
    })();
    let shutdown = owner.shutdown();
    match (result, shutdown) {
        (Err(error), Err(cleanup)) => Err(error.with_context(&format!("owner shutdown failed: {cleanup}"))),
        (Err(error), _) => Err(error),
        (Ok(()), result) => result,
    }
}

/// Writes a JSON string without replacing invalid engine name units.
///
/// # Errors
/// Returns an error for invalid Unicode scalar values or an output failure.
pub(crate) fn write_name_json(output: &mut impl io::Write, units: &[u32]) -> RuntimeResult<()> {
    let write_error =
        |error: io::Error| RuntimeError::new("cannot write layout JSON").with_context(&error.to_string());
    output.write_all(b"\"").map_err(write_error)?;
    for &unit in units {
        match unit {
            0x22 => output.write_all(b"\\\"").map_err(write_error)?,
            0x5c => output.write_all(b"\\\\").map_err(write_error)?,
            0..=0x1f => write!(output, "\\u{unit:04x}").map_err(write_error)?,
            _ => {
                let scalar = char::from_u32(unit).ok_or_else(|| {
                    RuntimeError::new("object identity contains an invalid Unicode scalar")
                        .with_context(&format!("unit 0x{unit:08x}"))
                })?;
                let mut bytes = [0u8; 4];
                output.write_all(scalar.encode_utf8(&mut bytes).as_bytes()).map_err(write_error)?;
            }
        }
    }
    output.write_all(b"\"").map_err(write_error)
}

/// Snapshots only fields declared directly inside a loaded struct.
///
/// # Safety
/// `structure` must be a live canonical `UStruct` in `access`; its field chain
/// and metadata must remain rooted for the duration of the caller's use.
///
/// # Errors
/// Returns an error for a stale or cyclic field chain.
pub(crate) unsafe fn declared_fields(
    access: hp2_core::core_access::CoreAccess<'_>,
    structure: *mut hp2_abi::engine::generated::UStruct,
) -> RuntimeResult<Vec<*mut hp2_abi::engine::generated::UField>> {
    use hp2_abi::engine::generated::{UField, UObject};
    use std::collections::HashSet;

    if !access.contains_object(structure) {
        return Err(RuntimeError::new("struct metadata is not a live canonical object"));
    }
    // SAFETY: the caller guarantees that this object is a complete UStruct.
    let mut field = unsafe { (*structure).children.cast::<UField>() };
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    while !field.is_null() {
        if !access.contains_object(field) || !seen.insert(field) {
            return Err(RuntimeError::new("struct has a stale or cyclic field chain"));
        }
        // SAFETY: each checked field is an owned live UField from the UStruct
        // chain; only scalar pointers are copied and no callback is invoked.
        let (outer, next) = unsafe { ((*field.cast::<UObject>()).outer, (*field).next.cast::<UField>()) };
        if outer == structure.cast() {
            result.push(field);
        }
        field = next;
    }
    Ok(result)
}

/// Resolved scalar layout and referenced type of a canonical property.
pub(crate) struct PropertyLayout {
    pub(crate) identity: Vec<u32>,
    pub(crate) kind: Vec<u32>,
    pub(crate) offset: i32,
    pub(crate) element_size: i32,
    pub(crate) array_dim: i32,
    pub(crate) property_flags: u32,
    pub(crate) bit_mask: u32,
    pub(crate) type_identity: Option<Vec<u32>>,
}

/// Copies a reflected property layout after validating its extent.
///
/// # Safety
/// `property` is a live canonical `UProperty`, rooted with its owner; `size`
/// is the size of the containing canonical struct or function storage.
///
/// # Errors
/// Reports missing metadata, invalid bounds, or invalid packed bool masks.
pub(crate) unsafe fn property_layout(
    access: hp2_core::core_access::CoreAccess<'_>,
    property: *mut hp2_abi::engine::generated::UProperty,
    size: i32,
) -> RuntimeResult<PropertyLayout> {
    use hp2_abi::engine::generated::{
        UBoolProperty, UByteProperty, UClassProperty, UObject, UObjectProperty, UStructProperty,
    };

    if !access.contains_object(property) {
        return Err(RuntimeError::new("property metadata is not a live canonical object"));
    }
    // SAFETY: the caller guarantees a live UProperty and these are its
    // fixed-width reflected prefix members; no callback occurs in this block.
    let (offset, element_size, array_dim, property_flags, class) = unsafe {
        (
            (*property).offset,
            (*property).element_size,
            (*property).array_dim,
            (*property).property_flags,
            (*property.cast::<UObject>()).class,
        )
    };
    let identity = unsafe { access.object_path_text(property.cast())? };
    if offset < 0
        || element_size <= 0
        || array_dim <= 0
        || size < 0
        || element_size
            .checked_mul(array_dim)
            .and_then(|bytes| offset.checked_add(bytes))
            .is_none_or(|end| end > size)
    {
        return Err(RuntimeError::new("property extent is unresolved or outside owner storage")
            .with_utf32_context(identity));
    }
    if class.is_null() || !access.contains_object(class) {
        return Err(RuntimeError::new("property class is unresolved").with_utf32_context(identity));
    }
    // SAFETY: the property and its checked class belong to this live owner.
    let kind = unsafe { access.object_path_text(class.cast())? };
    let kind_text: String = kind
        .iter()
        .map(|&unit| char::from_u32(unit).ok_or_else(|| RuntimeError::new("invalid property class identity")))
        .collect::<RuntimeResult<_>>()?;
    // SAFETY: the canonical class identity selects the corresponding concrete
    // reflected descriptor layout, and all values are copied before callbacks.
    let (bit_mask, type_pointer) = unsafe {
        match kind_text.as_str() {
            "Core.BoolProperty" => ((*property.cast::<UBoolProperty>()).bit_mask, std::ptr::null_mut()),
            "Core.ByteProperty" => (0, (*property.cast::<UByteProperty>()).r#enum),
            "Core.ObjectProperty" => (0, (*property.cast::<UObjectProperty>()).property_class),
            "Core.ClassProperty" => (0, (*property.cast::<UClassProperty>()).meta_class),
            "Core.StructProperty" => (0, (*property.cast::<UStructProperty>()).r#struct),
            _ => (0, std::ptr::null_mut()),
        }
    };
    if kind_text == "Core.BoolProperty" && (bit_mask == 0 || !bit_mask.is_power_of_two()) {
        return Err(RuntimeError::new("bool property has unresolved bit mask").with_utf32_context(identity));
    }
    if matches!(kind_text.as_str(), "Core.ObjectProperty" | "Core.ClassProperty" | "Core.StructProperty")
        && type_pointer.is_null()
    {
        return Err(RuntimeError::new("property referenced type is unresolved").with_utf32_context(identity));
    }
    let type_identity = if type_pointer.is_null() {
        None
    } else {
        if !access.contains_object(type_pointer) {
            return Err(
                RuntimeError::new("property referenced type is not live").with_utf32_context(identity)
            );
        }
        // SAFETY: the checked pointer identifies a live object in this owner.
        Some(unsafe { access.object_path_text(type_pointer.cast())? })
    };
    Ok(PropertyLayout {
        identity,
        kind,
        offset,
        element_size,
        array_dim,
        property_flags,
        bit_mask,
        type_identity,
    })
}

type Access<'a> = hp2_core::core_access::CoreAccess<'a>;
type Object = hp2_abi::engine::generated::UObject;
type Property = hp2_abi::engine::generated::UProperty;
type Structure = hp2_abi::engine::generated::UStruct;
type Field = hp2_abi::engine::generated::UField;

fn output_error(error: io::Error) -> RuntimeError {
    RuntimeError::new("cannot write layout JSON").with_context(&error.to_string())
}

macro_rules! json_write {
    ($out:expr, $($arg:tt)*) => {
        std::io::Write::write_fmt($out, format_args!($($arg)*)).map_err(output_error)?
    };
}

unsafe fn object_name(access: Access<'_>, object: *mut Object) -> RuntimeResult<Vec<u32>> {
    if object.is_null() || !access.contains_object(object) {
        return Err(RuntimeError::new("referenced metadata object is not live"));
    }
    // SAFETY: the object was checked against this owner's canonical table.
    unsafe { access.object_path_text(object) }
}

unsafe fn optional_name(
    access: Access<'_>,
    out: &mut impl io::Write,
    object: *mut Object,
) -> RuntimeResult<()> {
    if object.is_null() {
        json_write!(out, "null");
    } else {
        let name = unsafe { object_name(access, object)? };
        write_name_json(out, &name)?;
    }
    Ok(())
}

unsafe fn is_kind(access: Access<'_>, field: *mut Field, name: &str) -> RuntimeResult<bool> {
    let class = access.native_class(name)?;
    // SAFETY: caller supplies a live field and native_class returns a live class.
    Ok(unsafe { hp2_core::object_model::is_a(field.cast(), class.cast()) })
}

unsafe fn kind_name(access: Access<'_>, property: *mut Property) -> RuntimeResult<String> {
    if !access.contains_object(property) {
        return Err(RuntimeError::new("stale property descriptor"));
    }
    // SAFETY: the live property has the canonical UObject prefix.
    let class = unsafe { (*property.cast::<Object>()).class.cast::<Object>() };
    let name = unsafe { object_name(access, class)? };
    name.into_iter()
        .map(|unit| char::from_u32(unit).ok_or_else(|| RuntimeError::new("invalid property class name")))
        .collect()
}

unsafe fn array_header(value: *const u8) -> RuntimeResult<hp2_abi::engine::generated::TArrayRaw> {
    // SAFETY: caller has validated a complete TArrayRaw in reflected storage.
    let array = unsafe { std::ptr::read_unaligned(value.cast::<hp2_abi::engine::generated::TArrayRaw>()) };
    if array.num < 0 || array.max < array.num || (array.num > 0 && array.data.is_null()) {
        return Err(RuntimeError::new("invalid reflected array storage"));
    }
    Ok(array)
}

fn require_width(actual: usize, required: usize) -> RuntimeResult<()> {
    if actual < required {
        Err(RuntimeError::new("property element is smaller than its canonical representation"))
    } else {
        Ok(())
    }
}

/// Writes one complete value, with its concrete property supplying the type.
unsafe fn default_value(
    access: Access<'_>,
    out: &mut impl io::Write,
    property: *mut Property,
    value: *const u8,
    width: usize,
    depth: usize,
) -> RuntimeResult<()> {
    use hp2_abi::engine::generated::{
        FName, TArrayRaw, UArrayProperty, UBoolProperty, UFixedArrayProperty, UStructProperty,
    };
    use std::mem::size_of;
    use std::ptr;
    if depth > 64 {
        return Err(RuntimeError::new("default value nesting exceeds 64"));
    }
    let kind = unsafe { kind_name(access, property)? };
    match kind.as_str() {
        "Core.ByteProperty" => {
            require_width(width, 1)?;
            json_write!(out, "{}", unsafe { ptr::read_unaligned(value) });
        }
        "Core.IntProperty" => {
            require_width(width, size_of::<i32>())?;
            json_write!(out, "{}", unsafe { ptr::read_unaligned(value.cast::<i32>()) });
        }
        "Core.FloatProperty" => {
            require_width(width, size_of::<u32>())?;
            json_write!(out, "{{\"bits\":{}}}", unsafe { ptr::read_unaligned(value.cast::<u32>()) });
        }
        "Core.BoolProperty" => {
            require_width(width, size_of::<u32>())?;
            let mask = unsafe { (*property.cast::<UBoolProperty>()).bit_mask };
            if mask == 0 || !mask.is_power_of_two() {
                return Err(RuntimeError::new("invalid default bool mask"));
            }
            let bits = unsafe { ptr::read_unaligned(value.cast::<u32>()) };
            json_write!(out, "{}", if bits & mask != 0 { "true" } else { "false" });
        }
        "Core.NameProperty" => {
            require_width(width, size_of::<FName>())?;
            let name = unsafe { ptr::read_unaligned(value.cast::<FName>()) };
            write_name_json(out, &access.name_text(name.index)?)?;
        }
        "Core.ObjectProperty" | "Core.ClassProperty" => {
            require_width(width, size_of::<*mut Object>())?;
            let object = unsafe { ptr::read_unaligned(value.cast::<*mut Object>()) };
            unsafe {
                optional_name(access, out, object)?;
            }
        }
        "Core.StrProperty" => {
            require_width(width, size_of::<TArrayRaw>())?;
            let array = unsafe { array_header(value)? };
            if (array.num as usize)
                .checked_mul(size_of::<u32>())
                .is_none_or(|size| size > isize::MAX as usize)
            {
                return Err(RuntimeError::new("FString extent overflow"));
            }
            json_write!(out, "{{\"units\":[");
            for index in 0..array.num as usize {
                if index != 0 {
                    json_write!(out, ",");
                }
                // SAFETY: FString owns num initialized TCHAR units.
                let unit = unsafe { ptr::read_unaligned(array.data.cast::<u32>().add(index)) };
                json_write!(out, "{unit}");
            }
            json_write!(out, "]}}");
        }
        "Core.ArrayProperty" | "Core.FixedArrayProperty" => {
            let (inner, data, count) = if kind == "Core.ArrayProperty" {
                require_width(width, size_of::<TArrayRaw>())?;
                let array = unsafe { array_header(value)? };
                (
                    unsafe { (*property.cast::<UArrayProperty>()).inner.cast::<Property>() },
                    array.data.cast::<u8>() as *const u8,
                    array.num as usize,
                )
            } else {
                let fixed = property.cast::<UFixedArrayProperty>();
                let count = unsafe { (*fixed).count };
                if count < 0 {
                    return Err(RuntimeError::new("negative fixed array count"));
                }
                (unsafe { (*fixed).inner.cast::<Property>() }, value, count as usize)
            };
            if !access.contains_object(inner) {
                return Err(RuntimeError::new("array inner property is unresolved"));
            }
            let element = unsafe { (*inner).element_size };
            let stride =
                usize::try_from(element).map_err(|_| RuntimeError::new("negative array element size"))?;
            if stride == 0 {
                return Err(RuntimeError::new("zero array element size"));
            }
            let extent =
                count.checked_mul(stride).ok_or_else(|| RuntimeError::new("array extent overflow"))?;
            if extent > isize::MAX as usize {
                return Err(RuntimeError::new("array extent exceeds pointer range"));
            }
            if kind == "Core.FixedArrayProperty" && extent > width {
                return Err(RuntimeError::new("fixed array exceeds property storage"));
            }
            json_write!(out, "[");
            for index in 0..count {
                if index != 0 {
                    json_write!(out, ",");
                }
                // SAFETY: extent is checked and the reflected array owns its elements.
                unsafe {
                    default_value(access, out, inner, data.add(index * stride), stride, depth + 1)?;
                }
            }
            json_write!(out, "]");
        }
        "Core.StructProperty" => {
            let structure = unsafe { (*property.cast::<UStructProperty>()).r#struct.cast::<Structure>() };
            if !access.contains_object(structure) {
                return Err(RuntimeError::new("struct type is unresolved"));
            }
            let size = unsafe { (*structure).properties_size };
            if size < 0 || size as usize > width {
                return Err(RuntimeError::new("struct exceeds property storage"));
            }
            json_write!(out, "[");
            let mut first = true;
            let mut current = structure;
            let mut seen = std::collections::HashSet::new();
            while !current.is_null() {
                if !access.contains_object(current) || !seen.insert(current) {
                    return Err(RuntimeError::new("stale or cyclic struct inheritance"));
                }
                let owner_size = unsafe { (*current).properties_size };
                if owner_size < 0 || owner_size > size {
                    return Err(RuntimeError::new("inherited struct exceeds derived storage"));
                }
                for field in unsafe { declared_fields(access, current)? } {
                    if !unsafe { is_kind(access, field, "Core.Property")? } {
                        continue;
                    }
                    let descriptor = field.cast::<Property>();
                    let layout = unsafe { property_layout(access, descriptor, owner_size)? };
                    if !first {
                        json_write!(out, ",");
                    }
                    first = false;
                    json_write!(out, "{{\"identity\":");
                    write_name_json(out, &layout.identity)?;
                    json_write!(out, ",\"value\":");
                    unsafe {
                        property_default(access, out, descriptor, &layout, value, depth + 1)?;
                    }
                    json_write!(out, "}}");
                }
                // SAFETY: the checked struct has a UField prefix.
                current = unsafe { (*current.cast::<Field>()).super_field.cast::<Structure>() };
            }
            json_write!(out, "]");
        }
        "Core.MapProperty" => {
            return Err(RuntimeError::new("map default traversal is unavailable")
                .with_utf32_context(unsafe { object_name(access, property.cast())? }));
        }
        _ => {
            return Err(RuntimeError::new("unsupported property default kind")
                .with_context(&kind)
                .with_utf32_context(unsafe { object_name(access, property.cast())? }));
        }
    }
    Ok(())
}

unsafe fn property_default(
    access: Access<'_>,
    out: &mut impl io::Write,
    property: *mut Property,
    layout: &PropertyLayout,
    base: *const u8,
    depth: usize,
) -> RuntimeResult<()> {
    let dim = layout.array_dim as usize;
    if dim != 1 {
        json_write!(out, "[");
    }
    for index in 0..dim {
        if index != 0 {
            json_write!(out, ",");
        }
        let offset = layout.offset as usize + index * layout.element_size as usize;
        // SAFETY: property_layout validated the complete fixed-array extent.
        unsafe {
            default_value(access, out, property, base.add(offset), layout.element_size as usize, depth)?;
        }
    }
    if dim != 1 {
        json_write!(out, "]");
    }
    Ok(())
}
unsafe fn write_export_index(out: &mut impl io::Write, object: *mut Object) -> RuntimeResult<()> {
    // SAFETY: caller supplies a live canonical UObject.
    let (linker, index) = unsafe { ((*object)._linker, (*object)._linker_index) };
    if linker.is_null() {
        json_write!(out, "null");
    } else if index < 0 {
        return Err(RuntimeError::new("linked metadata has an invalid export index"));
    } else {
        json_write!(out, "{index}");
    }
    Ok(())
}

unsafe fn write_property(
    access: Access<'_>,
    out: &mut impl io::Write,
    property: *mut Property,
    size: i32,
    defaults: Option<*const u8>,
) -> RuntimeResult<()> {
    unsafe { write_property_depth(access, out, property, size, defaults, 0) }
}

unsafe fn write_property_depth(
    access: Access<'_>,
    out: &mut impl io::Write,
    property: *mut Property,
    size: i32,
    defaults: Option<*const u8>,
    depth: usize,
) -> RuntimeResult<()> {
    use hp2_abi::engine::generated::{UArrayProperty, UFixedArrayProperty};
    if depth > 64 {
        return Err(RuntimeError::new("array property descriptor nesting exceeds 64"));
    }
    let layout = unsafe { property_layout(access, property, size)? };
    json_write!(out, "{{\"identity\":");
    write_name_json(out, &layout.identity)?;
    json_write!(out, ",\"export_index\":");
    unsafe {
        write_export_index(out, property.cast())?;
    }
    json_write!(out, ",\"kind\":");
    write_name_json(out, &layout.kind)?;
    json_write!(
        out,
        ",\"offset\":{},\"element_size\":{},\"array_dim\":{},\"property_flags\":{},\"bit_mask\":{},\"type_identity\":",
        layout.offset,
        layout.element_size,
        layout.array_dim,
        layout.property_flags,
        layout.bit_mask
    );
    if let Some(identity) = &layout.type_identity {
        write_name_json(out, identity)?;
    } else {
        json_write!(out, "null");
    }
    json_write!(out, ",\"rep_offset\":");
    if layout.property_flags & 0x20 != 0 {
        // CPF_Net gates serialization and initialization of this legacy member.
        let offset = unsafe { (*property).rep_offset };
        json_write!(out, "{offset}");
    } else {
        json_write!(out, "null");
    }
    json_write!(out, ",\"inner\":");
    let kind = unsafe { kind_name(access, property)? };
    let inner = match kind.as_str() {
        "Core.ArrayProperty" => unsafe { (*property.cast::<UArrayProperty>()).inner.cast::<Property>() },
        "Core.FixedArrayProperty" => unsafe {
            (*property.cast::<UFixedArrayProperty>()).inner.cast::<Property>()
        },
        _ => std::ptr::null_mut(),
    };
    if matches!(kind.as_str(), "Core.ArrayProperty" | "Core.FixedArrayProperty") {
        if !access.contains_object(inner) {
            return Err(
                RuntimeError::new("array inner property is unresolved").with_utf32_context(layout.identity)
            );
        }
        // SAFETY: the checked inner descriptor is a live canonical UProperty.
        let inner_size = unsafe {
            (*inner)
                .element_size
                .checked_mul((*inner).array_dim)
                .and_then(|extent| (*inner).offset.checked_add(extent))
        }
        .ok_or_else(|| RuntimeError::new("array inner layout overflow"))?;
        unsafe {
            write_property_depth(access, out, inner, inner_size, None, depth + 1)?;
        }
    } else {
        json_write!(out, "null");
    }
    if kind == "Core.FixedArrayProperty" {
        // SAFETY: the canonical kind selects the fixed-array descriptor.
        let count = unsafe { (*property.cast::<UFixedArrayProperty>()).count };
        if count < 0 {
            return Err(RuntimeError::new("negative fixed array count"));
        }
        json_write!(out, ",\"fixed_count\":{count}");
    }
    json_write!(out, ",\"default\":");
    if let Some(base) = defaults {
        unsafe {
            property_default(access, out, property, &layout, base, 0)?;
        }
    } else {
        json_write!(out, "null");
    }
    json_write!(out, "}}");
    Ok(())
}
unsafe fn script_storage(structure: *mut Structure) -> RuntimeResult<hp2_abi::engine::generated::TArrayRaw> {
    // SAFETY: caller supplies a live UStruct with its initialized script array.
    let script = unsafe { std::ptr::read_unaligned(std::ptr::addr_of!((*structure).script)) };
    if script.num < 0 || script.max < script.num || (script.num > 0 && script.data.is_null()) {
        return Err(RuntimeError::new("invalid struct script storage"));
    }
    Ok(script)
}

unsafe fn write_function(
    access: Access<'_>,
    out: &mut impl io::Write,
    function: *mut hp2_abi::engine::generated::UFunction,
) -> RuntimeResult<()> {
    let identity = unsafe { object_name(access, function.cast())? };
    // SAFETY: the caller has identified a canonical UFunction.
    let (size, align, parms_size, num_parms, return_offset, flags, native) = unsafe {
        (
            (*function.cast::<Structure>()).properties_size,
            (*function.cast::<Structure>()).properties_align,
            (*function).parms_size,
            (*function).num_parms,
            (*function).return_value_offset,
            (*function).function_flags,
            (*function).i_native,
        )
    };
    let script_size = unsafe { script_storage(function.cast())? }.num;
    if size < 0 || i32::from(parms_size) > size {
        return Err(
            RuntimeError::new("function parameter storage is unresolved").with_utf32_context(identity)
        );
    }
    json_write!(out, "{{\"identity\":");
    write_name_json(out, &identity)?;
    json_write!(out, ",\"export_index\":");
    unsafe {
        write_export_index(out, function.cast())?;
    }
    json_write!(
        out,
        ",\"properties_size\":{size},\"properties_align\":{align},\"script_size\":{script_size},\"parms_size\":{parms_size},\"num_parms\":{num_parms},\"return_value_offset\":{return_offset},\"function_flags\":{flags},\"native_index\":{native},\"fields\":["
    );
    let mut first = true;
    for field in unsafe { declared_fields(access, function.cast())? } {
        if !unsafe { is_kind(access, field, "Core.Property")? } {
            continue;
        }
        if !first {
            json_write!(out, ",");
        }
        first = false;
        unsafe {
            write_property(access, out, field.cast(), size, None)?;
        }
    }
    json_write!(out, "]}}");
    Ok(())
}

unsafe fn write_state(
    access: Access<'_>,
    out: &mut impl io::Write,
    state: *mut hp2_abi::engine::generated::UState,
) -> RuntimeResult<()> {
    let identity = unsafe { object_name(access, state.cast())? };
    // SAFETY: the caller has identified a canonical UState.
    let (super_state, flags, probe, ignore, labels) = unsafe {
        (
            (*state.cast::<Field>()).super_field.cast::<Object>(),
            (*state).state_flags,
            (*state).probe_mask,
            (*state).ignore_mask,
            (*state).label_table_offset,
        )
    };
    json_write!(out, "{{\"identity\":");
    write_name_json(out, &identity)?;
    json_write!(out, ",\"export_index\":");
    unsafe {
        write_export_index(out, state.cast())?;
    }
    json_write!(out, ",\"super\":");
    unsafe {
        optional_name(access, out, super_state)?;
    }
    let script = unsafe { script_storage(state.cast())? };
    json_write!(
        out,
        ",\"script_size\":{},\"state_flags\":{flags},\"probe_mask\":{probe},\"ignore_mask\":{ignore},\"label_table_offset\":{labels},\"labels\":[",
        script.num
    );
    if labels != hp2_core::vm_state::NO_LABEL_TABLE {
        let mut offset = usize::from(labels);
        let mut first = true;
        loop {
            if offset.checked_add(8).is_none_or(|end| end > script.num as usize) {
                return Err(RuntimeError::new("state label table exceeds script storage")
                    .with_utf32_context(identity));
            }
            // SAFETY: both unaligned i32 values are within the checked script array.
            let (name, code) = unsafe {
                let entry = script.data.cast::<u8>().add(offset);
                (entry.cast::<i32>().read_unaligned(), entry.add(4).cast::<i32>().read_unaligned())
            };
            if name == hp2_core::vm_state::NAME_NONE {
                break;
            }
            if code < 0 || code >= script.num {
                return Err(RuntimeError::new("state label code offset is outside script storage")
                    .with_utf32_context(identity));
            }
            if !first {
                json_write!(out, ",");
            }
            first = false;
            json_write!(out, "{{\"name\":");
            write_name_json(out, &access.name_text(name)?)?;
            json_write!(out, ",\"offset\":{code}}}");
            offset += 8;
        }
    }
    json_write!(out, "]}}");
    Ok(())
}

unsafe fn write_class(
    access: Access<'_>,
    out: &mut impl io::Write,
    item: &ClassExport,
    class: *mut hp2_abi::engine::generated::UClass,
) -> RuntimeResult<()> {
    let identity = unsafe { object_name(access, class.cast())? };
    if identity != item.identity {
        return Err(RuntimeError::new("loaded class identity does not match package export")
            .with_utf32_context(item.identity.clone()));
    }
    // SAFETY: the loaded class is rooted and remains live during this report.
    let state = class.cast::<hp2_abi::engine::generated::UState>();
    let (size, parent, align, flags, state_flags, probe, ignore, labels) = unsafe {
        (
            (*class).properties_size,
            (*class).super_field.cast::<Object>(),
            (*class.cast::<Structure>()).properties_align,
            (*class).class_flags,
            (*state).state_flags,
            (*state).probe_mask,
            (*state).ignore_mask,
            (*state).label_table_offset,
        )
    };
    let script_size = unsafe { script_storage(class.cast())? }.num;
    let defaults = unsafe { access.default_object(class)? }.cast::<u8>();
    let fields = unsafe { declared_fields(access, class.cast())? };
    let mut properties = Vec::new();
    let mut functions = Vec::new();
    let mut states = Vec::new();
    for field in fields {
        if unsafe { is_kind(access, field, "Core.Property")? } {
            properties.push(field);
        } else if unsafe { is_kind(access, field, "Core.Function")? } {
            functions.push(field);
        } else if unsafe { is_kind(access, field, "Core.State")? }
            && !unsafe { is_kind(access, field, "Core.Class")? }
        {
            states.push(field);
        }
    }
    for &state in &states {
        for field in unsafe { declared_fields(access, state.cast())? } {
            if unsafe { is_kind(access, field, "Core.Function")? } {
                functions.push(field);
            }
        }
    }
    let package_path =
        item.package_path.to_str().ok_or_else(|| RuntimeError::new("package path is not valid Unicode"))?;
    json_write!(out, "{{\"identity\":");
    write_name_json(out, &identity)?;
    json_write!(out, ",\"package_path\":");
    write_name_json(out, &package_path.chars().map(u32::from).collect::<Vec<_>>())?;
    json_write!(
        out,
        ",\"package_sha256\":\"{}\",\"export_index\":{},\"super\":",
        item.package_sha256,
        item.export_index
    );
    unsafe {
        optional_name(access, out, parent)?;
    }
    json_write!(
        out,
        ",\"properties_size\":{size},\"properties_align\":{align},\"script_size\":{script_size},\"class_flags\":{flags},\"state_flags\":{state_flags},\"probe_mask\":{probe},\"ignore_mask\":{ignore},\"label_table_offset\":{labels},\"fields\":["
    );
    for (index, field) in properties.into_iter().enumerate() {
        if index != 0 {
            json_write!(out, ",");
        }
        unsafe {
            write_property(access, out, field.cast(), size, Some(defaults))?;
        }
    }
    json_write!(out, "],\"functions\":[");
    for (index, field) in functions.into_iter().enumerate() {
        if index != 0 {
            json_write!(out, ",");
        }
        unsafe {
            write_function(access, out, field.cast())?;
        }
    }
    json_write!(out, "],\"states\":[");
    for (index, field) in states.into_iter().enumerate() {
        if index != 0 {
            json_write!(out, ",");
        }
        unsafe {
            write_state(access, out, field.cast())?;
        }
    }
    json_write!(out, "],\"inherited_defaults\":[");
    let mut current = parent.cast::<Structure>();
    let mut seen = std::collections::HashSet::new();
    let mut first = true;
    while !current.is_null() {
        if !access.contains_object(current) || !seen.insert(current) {
            return Err(RuntimeError::new("invalid class default inheritance chain"));
        }
        for field in unsafe { declared_fields(access, current)? } {
            if !unsafe { is_kind(access, field, "Core.Property")? } {
                continue;
            }
            let layout = unsafe { property_layout(access, field.cast(), size)? };
            if !first {
                json_write!(out, ",");
            }
            first = false;
            json_write!(out, "{{\"field\":");
            write_name_json(out, &layout.identity)?;
            json_write!(out, ",\"value\":");
            unsafe {
                property_default(access, out, field.cast(), &layout, defaults, 0)?;
            }
            json_write!(out, "}}");
        }
        // SAFETY: the checked class owns a canonical metadata superclass link.
        current = unsafe { (*current.cast::<Field>()).super_field.cast() };
    }
    json_write!(out, "]}}");
    Ok(())
}

unsafe fn write_types(access: Access<'_>, out: &mut impl io::Write) -> RuntimeResult<()> {
    use hp2_abi::engine::generated::{FName, UEnum};
    let struct_class = access.native_class("Core.Struct")?;
    let state_class = access.native_class("Core.State")?;
    let function_class = access.native_class("Core.Function")?;
    let enum_class = access.native_class("Core.Enum")?;
    let mut types = Vec::new();
    for index in 0..access.object_count() {
        let object = access.object_at(index);
        if object.is_null() {
            continue;
        }
        // SAFETY: object_at returns a live owner object; all class pointers
        // were resolved in the same owner before taking this snapshot.
        let (is_enum, is_struct, is_state, is_function) = unsafe {
            (
                hp2_core::object_model::is_a(object.cast(), enum_class.cast()),
                hp2_core::object_model::is_a(object.cast(), struct_class.cast()),
                hp2_core::object_model::is_a(object.cast(), state_class.cast()),
                hp2_core::object_model::is_a(object.cast(), function_class.cast()),
            )
        };
        if is_enum || (is_struct && !is_state && !is_function) {
            // SAFETY: prevent this metadata from being collected across callbacks.
            unsafe {
                access.add_root(object);
            }
            types.push((object, is_enum));
        }
    }
    json_write!(out, "[");
    for (index, (object, is_enum)) in types.into_iter().enumerate() {
        if index != 0 {
            json_write!(out, ",");
        }
        let identity = unsafe { object_name(access, object)? };
        json_write!(out, "{{\"identity\":");
        write_name_json(out, &identity)?;
        json_write!(out, ",\"export_index\":");
        unsafe {
            write_export_index(out, object)?;
        }
        if is_enum {
            // SAFETY: is-a Core.Enum establishes the UEnum allocation.
            let names = unsafe { array_header(std::ptr::addr_of!((*object.cast::<UEnum>()).names).cast())? };
            if (names.num as usize)
                .checked_mul(std::mem::size_of::<FName>())
                .is_none_or(|bytes| bytes > isize::MAX as usize)
            {
                return Err(RuntimeError::new("enum names exceed pointer range").with_utf32_context(identity));
            }
            json_write!(out, ",\"kind\":\"enum\",\"names\":[");
            for index in 0..names.num as usize {
                if index != 0 {
                    json_write!(out, ",");
                }
                // SAFETY: names is the initialized canonical FName array.
                let name = unsafe { names.data.cast::<FName>().add(index).read_unaligned() };
                write_name_json(out, &access.name_text(name.index)?)?;
            }
            json_write!(out, "]}}");
        } else {
            let structure = object.cast::<Structure>();
            // SAFETY: is-a Core.Struct, excluding states/functions, establishes UStruct.
            let (size, align, parent) = unsafe {
                (
                    (*structure).properties_size,
                    (*structure).properties_align,
                    (*structure.cast::<Field>()).super_field.cast::<Object>(),
                )
            };
            if size < 0 {
                return Err(RuntimeError::new("struct size is unresolved").with_utf32_context(identity));
            }
            let script_size = unsafe { script_storage(structure)? }.num;
            json_write!(
                out,
                ",\"kind\":\"struct\",\"properties_size\":{size},\"properties_align\":{align},\"script_size\":{script_size},\"super\":"
            );
            unsafe {
                optional_name(access, out, parent)?;
            }
            json_write!(out, ",\"fields\":[");
            let mut first = true;
            for field in unsafe { declared_fields(access, structure)? } {
                if !unsafe { is_kind(access, field, "Core.Property")? } {
                    continue;
                }
                if !first {
                    json_write!(out, ",");
                }
                first = false;
                unsafe {
                    write_property(access, out, field.cast(), size, None)?;
                }
            }
            json_write!(out, "]}}");
        }
    }
    json_write!(out, "]");
    Ok(())
}

/// Loads canonical metadata and writes a complete script-layout report.
///
/// # Errors
/// Reports the first input, reflection, serialization, output, or teardown error.
pub fn run(root: &Path, output: &Path) -> RuntimeResult<()> {
    use std::io::Write as _;
    let root = fs::canonicalize(root).map_err(|error| {
        RuntimeError::new("cannot resolve data root").with_context(&format!("{}: {error}", root.display()))
    })?;
    let root_text = root.to_str().ok_or_else(|| RuntimeError::new("data root is not valid Unicode"))?;
    let classes = discover_classes(&root)?;
    let file = fs::OpenOptions::new().write(true).create_new(true).open(output).map_err(|error| {
        RuntimeError::new("cannot create layout output")
            .with_context(&format!("{}: {error}", output.display()))
    })?;
    let mut writer = io::BufWriter::new(file);
    let result = (|| {
        // Canonical config loading may persist values during owner teardown.
        // Keep the inspected retail root immutable and retain isolated copies.
        let config = output.with_extension("config");
        fs::create_dir(&config).map_err(|error| {
            RuntimeError::new("cannot create private layout configuration")
                .with_context(&format!("{}: {error}", config.display()))
        })?;
        for name in ["Default.ini", "DefUser.ini"] {
            fs::copy(root.join("System").join(name), config.join(name)).map_err(|error| {
                RuntimeError::new("cannot stage layout configuration")
                    .with_context(&format!("{name}: {error}"))
            })?;
        }
        json_write!(&mut writer, "{{\"schema_version\":1,\"data_root\":");
        write_name_json(&mut writer, &root_text.chars().map(u32::from).collect::<Vec<_>>())?;
        json_write!(&mut writer, ",\"classes\":[");
        let mut first = true;
        visit_loaded_classes(&root, &classes, &config, |access, item| {
            match item {
                LayoutVisit::Class(item, class) => {
                    if !first {
                        json_write!(&mut writer, ",");
                    }
                    first = false;
                    // SAFETY: the visitor roots this canonical class.
                    unsafe { write_class(access, &mut writer, item, class) }
                        .map_err(|error| error.with_utf32_context(item.identity.clone()))
                }
                LayoutVisit::Types => {
                    json_write!(&mut writer, "],\"types\":");
                    // SAFETY: this phase snapshots canonical, rooted type records.
                    unsafe { write_types(access, &mut writer) }
                }
            }
        })?;
        json_write!(&mut writer, "}}\n");
        writer.flush().map_err(output_error)
    })();
    drop(writer);
    if result.is_err()
        && let Err(error) = fs::remove_file(output)
    {
        return Err(result
            .expect_err("result is an error")
            .with_context(&format!("cannot remove incomplete output {}: {error}", output.display())));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::write_name_json;

    #[test]
    fn name_json_escapes_without_replacing_invalid_units() {
        let mut output = Vec::new();
        write_name_json(&mut output, &[b'"' as u32, b'\\' as u32, 0, 0x1f642])
            .expect("valid name units serialize");
        assert_eq!(output, "\"\\\"\\\\\\u0000🙂\"".as_bytes());
        assert!(write_name_json(&mut Vec::new(), &[0x110000]).is_err());
    }
}
