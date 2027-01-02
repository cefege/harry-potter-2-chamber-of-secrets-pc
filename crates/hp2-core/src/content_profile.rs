//! Immutable admitted content identity and owned package replacements.
//!
//! Admission policy belongs to the engine. Core retains generic package data;
//! no gameplay option lookup or filesystem work occurs in a spell callback.

use crate::{
    core_access::{RuntimeError, RuntimeResult},
    package_archive::PackageParts,
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const CONTENT_SCHEMA_VERSION: u32 = 1;
/// Increment only when a source change intentionally breaks current-save semantics.
pub const SAVE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug)]
pub struct ContentMod {
    pub id: String,
    pub version: String,
}

/// Parsed bytes admitted before a world is constructed, consumed by its first linker.
pub struct PackageOverride {
    pub(crate) logical_name: String,
    pub(crate) path: PathBuf,
    pub(crate) sha256: [u8; 32],
    pub(crate) guid: [u32; 4],
    pub(crate) prepared: RefCell<Option<PackageParts>>,
}

impl std::fmt::Debug for PackageOverride {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never dump retained texture payloads as part of CoreOptions diagnostics.
        formatter
            .debug_struct("PackageOverride")
            .field("logical_name", &self.logical_name)
            .field("path", &self.path)
            .field("guid", &self.guid)
            .finish_non_exhaustive()
    }
}

impl PackageOverride {
    /// The admission owner has already validated the package's exports and base GUID.
    pub fn new(logical_name: String, parts: PackageParts, sha256: [u8; 32]) -> RuntimeResult<Self> {
        let path =
            parts.path.clone().ok_or_else(|| RuntimeError::new("Admitted package has no source path"))?;
        Ok(Self { logical_name, path, sha256, guid: parts.summary.guid, prepared: RefCell::new(Some(parts)) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }
}

#[derive(Debug)]
pub struct ContentProfile {
    fingerprint: String,
    base_identity: String,
    mods: Vec<ContentMod>,
    pub(crate) packages: BTreeMap<String, PackageOverride>,
}

impl ContentProfile {
    pub fn new(
        fingerprint: [u8; 32],
        base_identity: [u8; 32],
        mods: Vec<ContentMod>,
        packages: BTreeMap<String, PackageOverride>,
    ) -> Self {
        Self {
            fingerprint: hex_digest(&fingerprint),
            base_identity: hex_digest(&base_identity),
            mods,
            packages,
        }
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub fn base_identity(&self) -> &str {
        &self.base_identity
    }
    pub fn mods(&self) -> &[ContentMod] {
        &self.mods
    }
    pub fn is_modded(&self) -> bool {
        !self.mods.is_empty()
    }

    pub(crate) fn package_override(&self, path: &Path) -> Option<&PackageOverride> {
        if let Some(package) = self.packages.values().find(|package| package.path == path) {
            return Some(package);
        }
        if path.extension().is_some_and(|extension| !extension.eq_ignore_ascii_case("utx")) {
            return None;
        }
        let stem = path.file_stem()?.to_str()?;
        self.packages.values().find(|package| package.logical_name.eq_ignore_ascii_case(stem))
    }
}

#[cfg(test)]
#[path = "content_profile_tests.rs"]
mod tests;

pub fn hex_digest(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(64);
    for &byte in digest {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 15) as usize] as char);
    }
    text
}
