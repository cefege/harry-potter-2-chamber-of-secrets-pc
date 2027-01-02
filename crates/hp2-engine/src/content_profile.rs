//! Explicit, immutable content admission. No discovery and no runtime mod lookups.

use crate::gameplay::flipendo::FlipendoTuning;
use hp2_bootstrap_paths::bootstrap_paths::{VerifiedRetail, VerifiedRetailEntry};
#[cfg(any(feature = "compiled-script-catalog", feature = "retail-bytecode"))]
use hp2_core::core_access::CoreOptions;
use hp2_core::{
    content_profile::{
        CONTENT_SCHEMA_VERSION, ContentMod, ContentProfile, PackageOverride, SAVE_SCHEMA_VERSION,
    },
    core_access::{RuntimeError, RuntimeResult},
    package_archive::{OwnedPackage, PackageObjectRef},
    sha256::{self, Sha256Context},
};
use hp2_ini::launcher::{Document, StrictSection};
use std::{
    collections::BTreeMap,
    fs,
    mem::MaybeUninit,
    path::{Path, PathBuf},
};

/// Only the admission constructor can produce a production content selection.
pub struct LoadedContent {
    #[cfg_attr(
        not(any(feature = "compiled-script-catalog", feature = "retail-bytecode")),
        allow(dead_code, reason = "only the player constructors install the admitted root")
    )]
    base: VerifiedRetail,
    profile: ContentProfile,
    #[cfg_attr(
        not(any(feature = "compiled-script-catalog", feature = "retail-bytecode")),
        allow(dead_code, reason = "only the player constructors install the admitted tuning")
    )]
    tuning: FlipendoTuning,
}

struct Mod {
    root: PathBuf,
    manifest: PathBuf,
    id: String,
    version: String,
    horizontal: Option<f32>,
    vertical: Option<f32>,
    textures: Vec<TextureClaim>,
}
struct TextureClaim {
    stem: String,
    file: String,
}

impl LoadedContent {
    /// Validates every selected manifest and replacement before publishing any content.
    pub fn load(base: VerifiedRetail, selected_roots: &[PathBuf], user_root: &Path) -> RuntimeResult<Self> {
        let user_root = fs::canonicalize(user_root).map_err(|error| fail(user_root, "user_root", error))?;
        let mut mods: Vec<Mod> = Vec::with_capacity(selected_roots.len());
        for selected in selected_roots {
            let root = fs::canonicalize(selected).map_err(|error| fail(selected, "root", error))?;
            if !root.is_dir() {
                return Err(fail(selected, "root", "not a directory"));
            }
            for protected in [base.root(), user_root.as_path()] {
                if root.starts_with(protected) || protected.starts_with(&root) {
                    return Err(fail(
                        selected,
                        "root",
                        format!("overlaps protected root {}", protected.display()),
                    ));
                }
            }
            if let Some(previous) = mods.iter().find(|previous| previous.root == root) {
                return Err(fail(
                    selected,
                    "root",
                    format!("duplicate canonical root of {} ({})", previous.id, previous.manifest.display()),
                ));
            }
            mods.push(read_mod(root)?);
        }
        mods.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        for pair in mods.windows(2) {
            if pair[0].id == pair[1].id {
                return Err(fail(
                    &pair[1].manifest,
                    "Mod.id",
                    format!("duplicate id {} also declared by {}", pair[0].id, pair[0].manifest.display()),
                ));
            }
        }
        let mut tuning = FlipendoTuning::default();
        let mut horizontal_owner: Option<&Mod> = None;
        let mut vertical_owner: Option<&Mod> = None;
        let mut texture_owners: BTreeMap<String, &Mod> = BTreeMap::new();
        // Detect every ownership conflict before opening package payloads.
        for item in &mods {
            for (field, supplied, owner, destination) in [
                (
                    "Flipendo.horizontal_scale",
                    item.horizontal,
                    &mut horizontal_owner,
                    &mut tuning.horizontal_scale,
                ),
                ("Flipendo.vertical_scale", item.vertical, &mut vertical_owner, &mut tuning.vertical_scale),
            ] {
                if let Some(value) = supplied {
                    if let Some(previous) = owner.as_ref() {
                        return Err(conflict(item, previous, field));
                    }
                    *owner = Some(item);
                    *destination = value;
                }
            }
            for texture in &item.textures {
                let key = texture.stem.to_ascii_lowercase();
                if let Some(previous) = texture_owners.insert(key, item) {
                    return Err(conflict(item, previous, &format!("TexturePackage.{}", texture.stem)));
                }
            }
        }
        let mut indexed: BTreeMap<String, Option<&VerifiedRetailEntry>> = BTreeMap::new();
        for entry in base.entries() {
            let path = Path::new(&entry.path);
            if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("utx")) {
                let stem = path
                    .file_stem()
                    .and_then(|value| value.to_str())
                    .expect("verified UTF-8 path")
                    .to_ascii_lowercase();
                indexed.entry(stem).and_modify(|entry| *entry = None).or_insert(Some(entry));
            }
        }
        let mut packages = BTreeMap::new();
        for item in &mods {
            for texture in &item.textures {
                let field = format!("TexturePackage.{}", texture.stem);
                let base_entry = indexed.get(&texture.stem.to_ascii_lowercase()).and_then(|entry| *entry)
                    .ok_or_else(|| fail(&item.manifest, &field, "not a unique existing indexed .utx package; scripts and maps cannot be overridden"))?;
                let path = checked_file(&item.root, &texture.file)
                    .map_err(|error| fail(&item.manifest, &field, error))?;
                if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("utx")) {
                    return Err(fail(&item.manifest, &field, "file must be a .utx package"));
                }
                let original = OwnedPackage::open(base.root().join(&base_entry.path))?;
                // The original index is already verified. A changed source must not define a new baseline.
                if digest(original.bytes()) != base_entry.sha256 {
                    return Err(fail(
                        &item.manifest,
                        &field,
                        "indexed base package changed after bootstrap verification",
                    ));
                }
                let replacement =
                    OwnedPackage::open(&path).map_err(|error| fail(&item.manifest, &field, error))?;
                validate_texture(&original, &replacement)
                    .map_err(|error| fail(&item.manifest, &field, error))?;
                let hash = digest(replacement.bytes());
                let logical_name = Path::new(&base_entry.path)
                    .file_stem()
                    .and_then(|value| value.to_str())
                    .expect("verified UTF-8 path")
                    .to_owned();
                packages.insert(
                    logical_name.to_ascii_lowercase(),
                    PackageOverride::new(logical_name, replacement.into_parts(), hash)?,
                );
            }
        }
        let mut base_hash = Hash::new();
        base_hash.field(b"hp2-retail-index-v1");
        for entry in base.entries() {
            base_hash.field(entry.path.as_bytes());
            base_hash.field(&entry.sha256);
        }
        let base_identity = base_hash.finish();
        let mut fingerprint = Hash::new();
        fingerprint.field(b"hp2-content");
        fingerprint.field(&CONTENT_SCHEMA_VERSION.to_le_bytes());
        fingerprint.field(&SAVE_SCHEMA_VERSION.to_le_bytes());
        fingerprint.field(&base_identity);
        fingerprint.field(&(mods.len() as u64).to_le_bytes());
        for item in &mods {
            fingerprint.field(item.id.as_bytes());
            fingerprint.field(item.version.as_bytes());
        }
        fingerprint.field(&tuning.horizontal_scale.to_bits().to_le_bytes());
        fingerprint.field(&tuning.vertical_scale.to_bits().to_le_bytes());
        fingerprint.field(&(packages.len() as u64).to_le_bytes());
        for (name, package) in &packages {
            fingerprint.field(name.as_bytes());
            fingerprint.field(package.sha256());
        }
        let identities =
            mods.into_iter().map(|item| ContentMod { id: item.id, version: item.version }).collect();
        Ok(Self {
            base,
            profile: ContentProfile::new(fingerprint.finish(), base_identity, identities, packages),
            tuning,
        })
    }

    pub fn profile(&self) -> &ContentProfile {
        &self.profile
    }

    /// Publishes the admitted profile into the player's Core options.
    #[cfg(any(feature = "compiled-script-catalog", feature = "retail-bytecode"))]
    pub(crate) fn install(self, options: &mut CoreOptions) -> RuntimeResult<FlipendoTuning> {
        let root = fs::canonicalize(&options.data_root)
            .map_err(|error| fail(&options.data_root, "data_root", error))?;
        if root != self.base.root() {
            return Err(fail(&options.data_root, "data_root", "does not match admitted retail root"));
        }
        if options.content_profile.is_some() {
            return Err(RuntimeError::new("CoreOptions already has a content profile"));
        }
        options.content_profile = Some(self.profile);
        Ok(self.tuning)
    }
}

fn fail(path: &Path, field: &str, detail: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::new(&format!("{}: {field}: {detail}", path.display()))
}
fn conflict(item: &Mod, previous: &Mod, field: &str) -> RuntimeError {
    fail(
        &item.manifest,
        field,
        format!("mod {} conflicts with mod {} ({})", item.id, previous.id, previous.manifest.display()),
    )
}

fn read_mod(root: PathBuf) -> RuntimeResult<Mod> {
    let manifest = root.join("mod.ini");
    let path = checked_file(&root, "mod.ini").map_err(|error| fail(&manifest, "manifest", error))?;
    let bytes = fs::read(&path).map_err(|error| fail(&manifest, "manifest", error))?;
    let document = Document::decode(&bytes).map_err(|error| fail(&manifest, "manifest", error))?;
    let sections = document.strict_sections().map_err(|error| fail(&manifest, "manifest", error))?;
    let mut item = Mod {
        root,
        manifest,
        id: String::new(),
        version: String::new(),
        horizontal: None,
        vertical: None,
        textures: Vec::new(),
    };
    let mut header = false;
    for section in sections {
        if section.name.eq_ignore_ascii_case("Mod") {
            header = true;
            let mut schema_version = false;
            for entry in section.entries {
                if entry.key.eq_ignore_ascii_case("schema_version") {
                    if entry.value != "1" {
                        return Err(fail(&item.manifest, "Mod.schema_version", "expected 1"));
                    }
                    schema_version = true;
                } else if entry.key.eq_ignore_ascii_case("id") {
                    let bytes = entry.value.as_bytes();
                    let initial =
                        bytes.first().is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
                    if !initial
                        || !bytes.iter().all(|byte| {
                            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(byte)
                        })
                    {
                        return Err(fail(
                            &item.manifest,
                            "Mod.id",
                            "expected lowercase ASCII [a-z0-9][a-z0-9._-]*",
                        ));
                    }
                    item.id = entry.value;
                } else if entry.key.eq_ignore_ascii_case("version") {
                    if entry.value.is_empty() || entry.value.chars().any(char::is_control) {
                        return Err(fail(
                            &item.manifest,
                            "Mod.version",
                            "expected nonempty printable version",
                        ));
                    }
                    item.version = entry.value;
                } else {
                    return Err(fail(&item.manifest, &format!("Mod.{}", entry.key), "unknown key"));
                }
            }
            for (key, present) in [
                ("schema_version", schema_version),
                ("id", !item.id.is_empty()),
                ("version", !item.version.is_empty()),
            ] {
                if !present {
                    return Err(fail(&item.manifest, &format!("Mod.{key}"), "missing key"));
                }
            }
        } else if section.name.eq_ignore_ascii_case("Flipendo") {
            for entry in section.entries {
                let destination = if entry.key.eq_ignore_ascii_case("horizontal_scale") {
                    &mut item.horizontal
                } else if entry.key.eq_ignore_ascii_case("vertical_scale") {
                    &mut item.vertical
                } else {
                    return Err(fail(&item.manifest, &format!("Flipendo.{}", entry.key), "unknown key"));
                };
                let value: f32 = entry.value.parse().map_err(|_| {
                    fail(
                        &item.manifest,
                        &format!("Flipendo.{}", entry.key),
                        "expected finite scale in 0..=10",
                    )
                })?;
                if !value.is_finite() || !(0.0..=10.0).contains(&value) {
                    return Err(fail(
                        &item.manifest,
                        &format!("Flipendo.{}", entry.key),
                        "expected finite scale in 0..=10",
                    ));
                }
                *destination = Some(value);
            }
        } else if section.name.get(..15).is_some_and(|prefix| prefix.eq_ignore_ascii_case("TexturePackage."))
        {
            let stem = &section.name[15..];
            if stem.is_empty() || stem.contains(['/', '\\']) || stem == "." || stem == ".." {
                return Err(fail(&item.manifest, &section.name, "invalid package stem"));
            }
            let file = texture_file(&item.manifest, &section)?;
            item.textures.push(TextureClaim { stem: stem.to_owned(), file });
        } else {
            return Err(fail(&item.manifest, &section.name, "unknown section"));
        }
    }
    if !header {
        return Err(fail(&item.manifest, "Mod", "missing section"));
    }
    if item.horizontal.is_none() && item.vertical.is_none() && item.textures.is_empty() {
        return Err(fail(&item.manifest, "contribution", "mod must supply tuning or a texture package"));
    }
    Ok(item)
}

fn texture_file(path: &Path, section: &StrictSection) -> RuntimeResult<String> {
    for entry in &section.entries {
        if !entry.key.eq_ignore_ascii_case("file") {
            return Err(fail(path, &format!("{}.{}", section.name, entry.key), "unknown key"));
        }
    }
    section
        .entries
        .first()
        .map(|entry| entry.value.clone())
        .ok_or_else(|| fail(path, &section.name, "missing file"))
}

/// Resolves each exact spelling, rejecting symlinks, aliases and case collisions.
fn checked_file(root: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\\')
        || relative.chars().any(char::is_control)
    {
        return Err("expected a nonempty safe POSIX relative file".into());
    }
    let mut path = root.to_owned();
    for component in relative.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err("empty, dot or parent path component".into());
        }
        let mut exact = false;
        let mut matches = 0;
        for entry in fs::read_dir(&path).map_err(|error| format!("{}: {error}", path.display()))? {
            let entry = entry.map_err(|error| error.to_string())?;
            if let Some(name) = entry.file_name().to_str()
                && name.eq_ignore_ascii_case(component)
            {
                matches += 1;
                exact |= name == component;
            }
        }
        if matches != 1 || !exact {
            return Err(format!("ambiguous, case-mismatched or missing path component {component:?}"));
        }
        path.push(component);
        if fs::symlink_metadata(&path).map_err(|error| error.to_string())?.file_type().is_symlink() {
            return Err(format!("symlink traversal at {}", path.display()));
        }
    }
    if !path.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    Ok(path)
}

fn validate_texture(base: &OwnedPackage, replacement: &OwnedPackage) -> RuntimeResult<()> {
    if base.summary().guid != replacement.summary().guid {
        return Err(RuntimeError::new("replacement GUID differs from indexed base"));
    }
    if export_shapes(base)? != export_shapes(replacement)? {
        return Err(RuntimeError::new("replacement object paths/classes differ from indexed base"));
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
enum TextureClass {
    Package,
    Texture,
    Palette,
}

fn ascii_name(units: &[u32], expected: &[u8]) -> bool {
    units.iter().copied().eq(expected.iter().copied().map(u32::from))
}

fn export_shapes(package: &OwnedPackage) -> RuntimeResult<BTreeMap<Vec<&[u32]>, TextureClass>> {
    let mut shapes = BTreeMap::new();
    for export in package.exports() {
        let class = match package.resolve_object_index(export.class_index)? {
            PackageObjectRef::Import(index) => {
                let value = &package.imports()[index];
                package.object_path(value.package_index, value.object_name)?
            }
            PackageObjectRef::Export(index) => {
                let value = &package.exports()[index];
                package.object_path(value.package_index, value.object_name)?
            }
            PackageObjectRef::Null => {
                return Err(RuntimeError::new("class export is not an eligible texture/package/palette"));
            }
        };
        let class = match class.as_slice() {
            [scope, name] if ascii_name(scope, b"Core") && ascii_name(name, b"Package") => {
                TextureClass::Package
            }
            [scope, name] if ascii_name(scope, b"Engine") && ascii_name(name, b"Texture") => {
                TextureClass::Texture
            }
            [scope, name] if ascii_name(scope, b"Engine") && ascii_name(name, b"Palette") => {
                TextureClass::Palette
            }
            _ => {
                return Err(RuntimeError::new(
                    "only Core.Package, Engine.Texture and Engine.Palette exports may be replaced",
                ));
            }
        };
        let path = package.object_path(export.package_index, export.object_name)?;
        if shapes.insert(path, class).is_some() {
            return Err(RuntimeError::new("duplicate exported object path"));
        }
    }
    Ok(shapes)
}

struct Hash {
    state: Sha256Context,
}
impl Hash {
    fn new() -> Self {
        let mut state = MaybeUninit::zeroed();
        // SAFETY: all bytes are initialized; init establishes the SHA state.
        unsafe {
            sha256::init(state.as_mut_ptr());
            Self { state: state.assume_init() }
        }
    }
    fn bytes(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(u32::MAX as usize) {
            // SAFETY: context is initialized and chunk is readable for the bounded length.
            unsafe {
                sha256::update(&mut self.state, chunk.as_ptr(), chunk.len() as u32);
            }
        }
    }
    fn field(&mut self, bytes: &[u8]) {
        self.bytes(&(bytes.len() as u64).to_le_bytes());
        self.bytes(bytes);
    }
    fn finish(mut self) -> [u8; 32] {
        let mut output = [0; 32];
        // SAFETY: context is initialized and output holds the complete digest.
        unsafe {
            sha256::final_digest(output.as_mut_ptr(), &mut self.state);
        }
        output
    }
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut hash = Hash::new();
    hash.bytes(bytes);
    hash.finish()
}

#[cfg(test)]
#[path = "content_profile_tests.rs"]
mod content_mod_contracts;
