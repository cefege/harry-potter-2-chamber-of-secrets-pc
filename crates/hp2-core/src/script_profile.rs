//! Frozen executable-package authority, independent of compiled body catalogs.
//!
//! The eleven hashes are the accepted frozen-retail executable census from
//! manifest ce31fda97bb5a7bf8c438f014d9ed18bbeb67bebc970406ec953727125601442.
//! They certify that frozen input, not original-media authenticity. Profile updates
//! require separate input acceptance; runtime manifests/configuration cannot add trust.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::core_class_specs::NativeRecordKind;
use crate::package_archive::PackageParts;
use hp2_abi::engine::generated::{FStateFrame, UObject};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ScriptExecutionAuthority {
    #[default]
    FrozenRetail,
    #[cfg(any(test, feature = "script-reference"))]
    SyntheticFixtures,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrozenPackageId(u8);

impl FrozenPackageId {
    pub(crate) fn name(self) -> &'static str {
        FROZEN_PACKAGES[self.0 as usize].name
    }
    pub(crate) fn sha256(self) -> [u8; 32] {
        FROZEN_PACKAGES[self.0 as usize].sha256
    }
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

struct FrozenPackage {
    name: &'static str,
    sha256: [u8; 32],
}

const FROZEN_PACKAGES: [FrozenPackage; 11] = [
    FrozenPackage {
        name: "Core",
        sha256: [
            0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d,
            0x86, 0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b,
        ],
    },
    FrozenPackage {
        name: "Editor",
        sha256: [
            0x93, 0x8a, 0x1c, 0x63, 0x3a, 0x08, 0x90, 0x95, 0xd1, 0x73, 0x5e, 0xa3, 0x32, 0x37, 0x83, 0x39,
            0xc9, 0xb9, 0xd4, 0xc5, 0x68, 0x33, 0xe7, 0xf3, 0xc5, 0xb2, 0x09, 0xad, 0x2f, 0xc9, 0xc1, 0x4d,
        ],
    },
    FrozenPackage {
        name: "Engine",
        sha256: [
            0xe6, 0xe8, 0xf3, 0xc3, 0xe6, 0xe3, 0x46, 0xbd, 0x53, 0x00, 0x8e, 0x89, 0xf1, 0x70, 0x6d, 0x7a,
            0x47, 0x19, 0x31, 0x7a, 0x34, 0xdd, 0xfb, 0x90, 0xd7, 0x30, 0x40, 0xab, 0xcf, 0x5f, 0xc2, 0x9c,
        ],
    },
    FrozenPackage {
        name: "Fire",
        sha256: [
            0xb2, 0xac, 0xb2, 0x2e, 0x82, 0xb7, 0x47, 0xfb, 0xc0, 0x93, 0x4c, 0x2e, 0x31, 0x15, 0xb6, 0xe3,
            0x94, 0x0f, 0xf9, 0x0a, 0x4a, 0x1e, 0xfb, 0xa6, 0x2c, 0xad, 0x27, 0x30, 0xf3, 0x38, 0x99, 0x38,
        ],
    },
    FrozenPackage {
        name: "HGame",
        sha256: [
            0xcd, 0x0c, 0x8b, 0x84, 0x9c, 0x8f, 0xab, 0x45, 0x29, 0x08, 0x49, 0xf8, 0xac, 0x14, 0x46, 0x95,
            0x36, 0xd4, 0x68, 0x78, 0x5f, 0x45, 0xaa, 0xc7, 0x4d, 0xd0, 0x24, 0x1f, 0xba, 0x87, 0x1c, 0xe3,
        ],
    },
    FrozenPackage {
        name: "HPModels",
        sha256: [
            0x6f, 0xa5, 0x5a, 0xa2, 0x8f, 0xa4, 0x4f, 0xa8, 0x2c, 0x05, 0xd9, 0xc9, 0xd8, 0x7a, 0xc3, 0x90,
            0xfd, 0x6a, 0x41, 0x1d, 0x34, 0x7e, 0xcf, 0x03, 0x32, 0x55, 0xe1, 0x47, 0x8a, 0x53, 0x7f, 0x5e,
        ],
    },
    FrozenPackage {
        name: "HPParticle",
        sha256: [
            0x8c, 0x3c, 0x73, 0xa9, 0xbe, 0x88, 0xcf, 0x50, 0xa2, 0x13, 0x5d, 0x2a, 0x7a, 0x7f, 0x13, 0x02,
            0x30, 0x5d, 0x23, 0xc6, 0x23, 0xc8, 0x68, 0x9f, 0x19, 0xd5, 0x21, 0x64, 0xa6, 0xd8, 0xa5, 0xb3,
        ],
    },
    FrozenPackage {
        name: "HPSounds",
        sha256: [
            0xc3, 0x84, 0xc3, 0xe9, 0x0e, 0x65, 0x71, 0x1d, 0x17, 0x47, 0xcc, 0x4f, 0xd4, 0xab, 0x55, 0x57,
            0xfd, 0x21, 0xd6, 0x38, 0xd2, 0xda, 0x83, 0xd6, 0x96, 0x06, 0xe6, 0x06, 0x82, 0xd0, 0xd8, 0x73,
        ],
    },
    FrozenPackage {
        name: "HProps",
        sha256: [
            0x72, 0x92, 0x86, 0x30, 0x59, 0x1d, 0xb0, 0xee, 0x62, 0xf9, 0xdd, 0xf6, 0x56, 0x18, 0xac, 0xa1,
            0x3c, 0xe1, 0x95, 0x40, 0xbf, 0xf7, 0xfa, 0x7e, 0xc2, 0x09, 0x28, 0xb9, 0x18, 0xa0, 0x6b, 0xd0,
        ],
    },
    FrozenPackage {
        name: "UWindow",
        sha256: [
            0x7e, 0x58, 0x78, 0xd0, 0xfe, 0x73, 0xbe, 0xfc, 0xb1, 0xbb, 0xcb, 0xc1, 0x97, 0x84, 0xb7, 0xf1,
            0x15, 0xd4, 0x36, 0x5b, 0x62, 0x06, 0x14, 0xa3, 0x34, 0xd4, 0x20, 0x87, 0x3a, 0x44, 0xd8, 0xbf,
        ],
    },
    FrozenPackage {
        name: "UnrealShare",
        sha256: [
            0xb7, 0xc1, 0xf1, 0x9a, 0xc1, 0x85, 0x4b, 0x75, 0xe8, 0xe3, 0x4c, 0xf8, 0x2e, 0x2d, 0xc8, 0xd4,
            0x7b, 0x02, 0xc4, 0xca, 0xcc, 0x71, 0xac, 0xe3, 0xfd, 0xdf, 0x79, 0x89, 0xac, 0xff, 0x26, 0xda,
        ],
    },
];

/// Copied from the allocation owner, never inferred from mutable UObject fields.
/// The native declaration bit survives a native Class acquiring/detaching an export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScriptObjectOrigin {
    package: Option<FrozenPackageId>,
    export_index: i32,
    native_class: bool,
}

impl Default for ScriptObjectOrigin {
    fn default() -> Self {
        Self { package: None, export_index: -1, native_class: false }
    }
}

impl ScriptObjectOrigin {
    pub(crate) fn native_class() -> Self {
        Self { native_class: true, ..Self::default() }
    }

    pub(crate) fn is_native_class(self) -> bool {
        self.native_class
    }

    pub(crate) fn frozen_export(self) -> Option<(FrozenPackageId, i32)> {
        self.package.map(|package| (package, self.export_index))
    }

    pub(crate) fn attach_frozen_export(
        &mut self,
        package: FrozenPackageId,
        export_index: i32,
    ) -> RuntimeResult<()> {
        if export_index < 0 {
            return Err(RuntimeError::new("Invalid original script export index"));
        }
        if self.package.is_some_and(|original| original != package || self.export_index != export_index) {
            return Err(RuntimeError::new("Original script export provenance cannot change"));
        }
        self.package = Some(package);
        self.export_index = export_index;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PackageAuthentication {
    pub(crate) frozen_package: Option<FrozenPackageId>,
    pub(crate) sha256: Option<[u8; 32]>,
}

/// Authenticate the already retained parser bytes before linker construction/imports.
pub(crate) fn authenticate_package(
    access: CoreAccess<'_>,
    name: &str,
    parts: &PackageParts,
) -> RuntimeResult<PackageAuthentication> {
    if !access.requires_frozen_script_profile() {
        return Ok(PackageAuthentication::default());
    }
    if let Some(index) = FROZEN_PACKAGES.iter().position(|package| package.name.eq_ignore_ascii_case(name)) {
        let package = FrozenPackageId(index as u8);
        let digest = hash_package_bytes(&parts.bytes);
        if digest != package.sha256() {
            return Err(RuntimeError::new("Executable package differs from the frozen retail profile")
                .with_context(&format!("{name}: expected {:02x?}, got {digest:02x?}", package.sha256())));
        }
        return Ok(PackageAuthentication { frozen_package: Some(package), sha256: Some(digest) });
    }
    if contains_executable_metadata(parts)? {
        return Err(
            RuntimeError::new("Executable package is not in the frozen retail profile").with_context(name)
        );
    }
    Ok(PackageAuthentication::default())
}

fn contains_executable_metadata(parts: &PackageParts) -> RuntimeResult<bool> {
    for export in &parts.exports {
        // Class definitions use zero; a positive class reference requires a
        // definition in this package. Neither is an asset-only container.
        if export.class_index >= 0 {
            return Ok(true);
        }
        let row = export
            .class_index
            .checked_neg()
            .and_then(|index| index.checked_sub(1))
            .ok_or_else(|| RuntimeError::new("Invalid package export class reference"))?
            as usize;
        let import = parts
            .imports
            .get(row)
            .ok_or_else(|| RuntimeError::new("Package export class import is out of range"))?;
        let name_index = usize::try_from(import.object_name)
            .map_err(|_| RuntimeError::new("Negative package class name index"))?;
        let name = &parts
            .names
            .get(name_index)
            .ok_or_else(|| RuntimeError::new("Package class name is out of range"))?
            .text;
        if [b"class".as_slice(), b"function", b"state"].iter().any(|expected| ascii_name_eq(name, expected)) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ascii_name_eq(units: &[u32], expected: &[u8]) -> bool {
    units
        .iter()
        .copied()
        .take_while(|unit| *unit != 0)
        .map(|unit| if (65..=90).contains(&unit) { unit + 32 } else { unit })
        .eq(expected.iter().copied().map(u32::from))
}

pub(crate) fn hash_package_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut digest = [0u8; 32];
    // SAFETY: zero is valid for the integer-only hash context; init establishes
    // its SHA state, and every supplied span remains borrowed until finalization.
    unsafe {
        let mut context = std::mem::MaybeUninit::<crate::sha256::Sha256Context>::zeroed().assume_init();
        crate::sha256::init(&raw mut context);
        for chunk in bytes.chunks(u32::MAX as usize) {
            crate::sha256::update(&raw mut context, chunk.as_ptr(), chunk.len() as u32);
        }
        crate::sha256::final_digest(digest.as_mut_ptr(), &raw mut context);
    }
    digest
}

impl CoreAccess<'_> {
    /// Authenticates a state's code owner and active state before the Engine
    /// performs admission observations or polls a latent native action.
    ///
    /// # Safety
    /// `frame` is a complete live canonical FStateFrame retained by its object
    /// through this synchronous check. Its node pointers satisfy normal frame
    /// lifetimes; this check neither executes nor consumes code.
    pub unsafe fn verify_state_frame_execution(self, frame: *mut FStateFrame) -> RuntimeResult<()> {
        self.require_script_execution()?;
        if frame.is_null() {
            return Err(RuntimeError::new("Null Core state frame"));
        }
        if !self.requires_frozen_script_profile() {
            return Ok(());
        }
        // SAFETY: the caller retains the complete frame; checks do not callback.
        let node = unsafe { (*frame).node.cast::<UObject>() };
        if node.is_null() {
            if !unsafe { (*frame).code }.is_null() {
                return Err(RuntimeError::new("State code has no authenticated owner"));
            }
        } else {
            unsafe {
                self.verify_script_node_profile(node)?;
            }
        }
        let state = unsafe { (*frame).state_node.cast::<UObject>() };
        if !state.is_null() && state != node {
            unsafe {
                self.verify_script_node_profile(state)?;
            }
        }
        Ok(())
    }

    pub(crate) fn script_object_origin(self, object: *mut UObject) -> RuntimeResult<ScriptObjectOrigin> {
        // SAFETY: index lookup does not dereference the caller's pointer. Copy
        // the origin; never retain an object-table borrow across any callback.
        let storage = unsafe { &*self.storage() };
        let index = storage
            .index_of(object.cast())
            .ok_or_else(|| RuntimeError::new("Script object is not canonical"))?;
        storage
            .script_origin(index)
            .ok_or_else(|| RuntimeError::new("Script object has no Rust-owned provenance"))
    }

    pub(crate) fn attach_frozen_script_export(
        self,
        object: *mut UObject,
        package: FrozenPackageId,
        export_index: i32,
    ) -> RuntimeResult<()> {
        // SAFETY: the engine-thread table owns this allocation; no callbacks
        // occur while the short mutable slot borrow updates immutable origin.
        let storage = unsafe { &mut *self.storage() };
        let index = storage
            .index_of(object.cast())
            .ok_or_else(|| RuntimeError::new("Script export is not canonical"))?;
        storage.attach_script_export(index, package, export_index)
    }

    /// Authenticate code metadata before admission, redirection or observations.
    /// A null/detached linker and mutable Native flags confer no authority.
    pub(crate) unsafe fn verify_script_node_profile(self, node: *mut UObject) -> RuntimeResult<()> {
        if !self.requires_frozen_script_profile() {
            return Ok(());
        }
        let origin = self.script_object_origin(node)?;
        if let Some((package, row)) = origin.frozen_export() {
            return unsafe { crate::core_loader::verify_frozen_export_profile(self, node, package, row) };
        }
        // SAFETY: owned-table membership precedes the canonical kind lookup.
        if origin.is_native_class() && unsafe { self.record_kind(node)? } == NativeRecordKind::Class {
            return Ok(());
        }
        Err(RuntimeError::new("Script node has no frozen executable-package provenance"))
    }

    /// Postload also sees assets/instances; their class must have authority,
    /// while Class/Function/State records require their own original export.
    pub(crate) unsafe fn verify_script_object_profile(self, object: *mut UObject) -> RuntimeResult<()> {
        if !self.requires_frozen_script_profile() || object.is_null() {
            return Ok(());
        }
        let origin = self.script_object_origin(object)?;
        if let Some((package, row)) = origin.frozen_export() {
            return unsafe { crate::core_loader::verify_frozen_export_profile(self, object, package, row) };
        }
        // SAFETY: membership was established above and no callback intervenes.
        let kind = unsafe { self.record_kind(object)? };
        if matches!(kind, NativeRecordKind::Class | NativeRecordKind::Function | NativeRecordKind::State) {
            unsafe { self.verify_script_node_profile(object) }
        } else {
            // SAFETY: the live object's canonical class is a metadata node.
            unsafe { self.verify_script_node_profile((*object).class.cast()) }
        }
    }
}
