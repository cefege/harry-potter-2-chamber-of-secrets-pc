use super::*;
use crate::core_access::{CoreOptions, CoreOwner};
use crate::package_archive::{OwnedPackage, PackageArchiveWriter, PackageSummary, write_package_summary};
use std::fs;

fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut context =
        unsafe { std::mem::MaybeUninit::<crate::sha256::Sha256Context>::zeroed().assume_init() };
    let mut result = [0; 32];
    // SAFETY: the context and digest are writable and the byte slice remains live.
    unsafe {
        crate::sha256::init(&mut context);
        crate::sha256::update(&mut context, bytes.as_ptr(), bytes.len() as u32);
        crate::sha256::final_digest(result.as_mut_ptr(), &mut context);
    }
    result
}

#[test]
fn admitted_package_resolution_and_retained_bytes() {
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("core-override-{}", std::process::id()));
    fs::create_dir_all(root.join("System")).unwrap();
    fs::write(root.join("System/Default.ini"), "[Core.System]\nPaths=../Textures/*.utx\n").unwrap();
    fs::write(root.join("System/DefUser.ini"), "").unwrap();
    let path = root.join("replacement.utx");
    let summary = PackageSummary {
        tag: 0x9e2a_83c1,
        version: 79,
        licensee_version: 0,
        package_flags: 0,
        name_count: 0,
        name_offset: 0,
        export_count: 0,
        export_offset: 0,
        import_count: 0,
        import_offset: 0,
        guid: [1, 2, 3, 4],
        generations: vec![],
    };
    let mut writer = PackageArchiveWriter::new();
    write_package_summary(&mut writer, &summary).unwrap();
    writer.write_to(&path).unwrap();
    let path = fs::canonicalize(path).unwrap();
    let parts = OwnedPackage::open(&path).unwrap().into_parts();
    let original = parts.bytes.clone();
    let mut packages = BTreeMap::new();
    packages
        .insert("logical".into(), PackageOverride::new("Logical".into(), parts, digest(&original)).unwrap());
    let long_dir = root.join("long-component".repeat(8)).join("another-component".repeat(8));
    fs::create_dir_all(&long_dir).unwrap();
    let long_path = long_dir.join("long-replacement.utx");
    writer.write_to(&long_path).unwrap();
    let long_parts = OwnedPackage::open(&long_path).unwrap().into_parts();
    packages.insert(
        "longlogical".into(),
        PackageOverride::new("LongLogical".into(), long_parts, digest(&original)).unwrap(),
    );
    let owner = CoreOwner::new(CoreOptions {
        content_profile: Some(ContentProfile::new([0; 32], [0; 32], vec![], packages)),
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output: |_, _, _| Ok(()),
        log_file: Some(fs::File::create(root.join("runtime.log")).unwrap()),
    })
    .unwrap();
    let access = owner.access();
    let mut output = [0; 256];
    for name in ["Logical", "Logical.utx"] {
        let units: Vec<u32> = name.chars().map(u32::from).collect();
        assert!(
            crate::package_file_owner::find_package_file(access, &units, Some(&summary.guid), &mut output)
                .unwrap()
        );
        assert_eq!(crate::native_path::path_from_units(&output).unwrap(), path);
        assert_eq!(crate::core_loader::package_path(access, Path::new(name)).unwrap(), Some(path.clone()));
    }
    assert!(
        crate::package_file_owner::find_package_file(
            access,
            crate::lit!("Logical"),
            Some(&[9; 4]),
            &mut output
        )
        .is_err()
    );
    let error =
        crate::package_file_owner::find_package_file(access, crate::lit!("LongLogical"), None, &mut output)
            .unwrap_err();
    assert!(error.to_string().contains("exceeds output capacity"), "{error}");
    let profile = access.content_profile().unwrap();
    assert!(profile.package_override(Path::new("Logical.u")).is_none());
    assert!(profile.package_override(Path::new("Logical.unr")).is_none());
    assert_eq!(profile.package_override(&path).unwrap().logical_name, "Logical");
    let mut changed = original.as_ref().clone();
    changed.push(42);
    fs::write(&path, changed).unwrap();
    let consumed = crate::core_loader::open_package(access, &path).unwrap();
    assert!(std::rc::Rc::ptr_eq(&original, &consumed.bytes));
    assert!(crate::core_loader::open_package(access, &path).is_err());
    fs::write(&path, original.as_ref()).unwrap();
    // SAFETY: the owner has initialized Core classes; no exports or external parent are supplied.
    let linker =
        unsafe { crate::core_loader::get_package_linker(access, &path, 1, std::ptr::null_mut(), None) }
            .unwrap();
    let logical_name = access.intern_str("Logical", crate::name_owner::FindName::Find).unwrap();
    let root = crate::core_loader::find_package_root(access, logical_name).unwrap();
    assert!(!root.is_null(), "the physical replacement leaf must not become the package root");
    // SAFETY: the returned linker and package root remain live until shutdown.
    assert_eq!(unsafe { (*linker).outer.cast() }, root);
    owner.shutdown().unwrap();
}
