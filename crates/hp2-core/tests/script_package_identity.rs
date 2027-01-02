//! Loaded package identity must survive source replacement without rereading disk.

use hp2_core::core_access::{CoreAccess, CoreOptions, CoreOwner, RuntimeResult};
use std::{fs, path::PathBuf, ptr};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

#[test]
fn canonical_linker_identity_uses_retained_bytes_and_rejects_foreign_pointers() {
    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let artifact = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"));
    let root = artifact.join(format!("script-package-identity-{}", std::process::id()));
    assert!(!root.exists(), "use a fresh isolated fixture directory");
    fs::create_dir_all(root.join("System")).unwrap();
    let bytes = fs::read(source.join("System/Core.u")).unwrap();
    assert_eq!(bytes.len(), 61684, "configured retail Core.u size");
    let path = root.join("System/Core.u");
    fs::write(&path, bytes).unwrap();
    let options = CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/System.ini"),
        user_ini: root.join("System/User.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    };
    // SAFETY: this metadata-only owner has no extra native declarations/context.
    let owner = unsafe { CoreOwner::with_native_classes_and_context_for_metadata(options, &[], ()) }.unwrap();
    let access = owner.access();
    // SAFETY: bootstrap is complete and this acquires the package tables without
    // constructing unrelated exports or executing script.
    let linker = unsafe { access.get_package_linker(&path, 0, ptr::null_mut(), None) }.unwrap();
    let expected = [
        0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d, 0x86,
        0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b,
    ];
    assert_eq!(access.linker_package_sha256(linker).unwrap(), expected);
    assert_eq!(access.linker_package_path(linker).unwrap(), path);
    fs::write(&path, b"replaced after load").unwrap();
    assert_eq!(access.linker_package_sha256(linker).unwrap(), expected);
    fs::remove_file(&path).unwrap();
    assert_eq!(access.linker_package_sha256(linker).unwrap(), expected);
    assert_eq!(access.linker_package_path(linker).unwrap(), path);
    let foreign = ptr::dangling_mut();
    assert!(access.linker_package_sha256(foreign).is_err());
    assert!(access.linker_package_path(foreign).is_err());
    assert!(access.linker_package_sha256(ptr::null_mut()).is_err());
    owner.shutdown().unwrap();
}

#[test]
fn executable_package_admission_is_required_with_an_empty_body_catalog() {
    use std::io::Write;

    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"))
        .join("System/Core.u");
    let artifact = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"));
    let mut accepted = [false; 2];
    for (case, changed) in [false, true].into_iter().enumerate() {
        let root = artifact.join(format!("script-package-admission-{changed}-{}", std::process::id()));
        assert!(!root.exists(), "use a fresh isolated fixture directory");
        fs::create_dir_all(root.join("System")).unwrap();
        let path = root.join("System/Core.u");
        fs::copy(&source, &path).unwrap();
        if changed {
            // Keep every original package table and export byte valid. Only the
            // whole-container identity changes; malformed input is not the repro.
            fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(&[0]).unwrap();
        }
        fs::write(root.join("System/System.ini"), "[Core.System]\nPaths=*.u\n").unwrap();
        fs::write(root.join("System/User.ini"), "").unwrap();
        let options = CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/System.ini"),
            user_ini: root.join("System/User.ini"),
            command_line: Vec::new(),
            output,
            log_file: None,
        };
        // SAFETY: empty declarations, context and catalogs retain frozen-profile
        // admission without implicitly installing production Core bodies.
        match unsafe { CoreOwner::with_native_classes_context_and_scripts(options, &[], (), &[], &[]) } {
            Ok(owner) => {
                let access = owner.access();
                // SAFETY: canonical bootstrap is complete; this is the public
                // loader boundary, with no compiled body catalog ever installed.
                let loaded = unsafe { access.get_package_linker(&path, 0, ptr::null_mut(), None) };
                accepted[case] = loaded.is_ok();
                let diagnostic = match loaded {
                    Ok(linker) => {
                        format!("accepted sha256={:02x?}\n", access.linker_package_sha256(linker).unwrap())
                    }
                    Err(error) => format!("rejected at loader boundary: {error}\n"),
                };
                fs::write(root.join("admission.txt"), diagnostic).unwrap();
                owner.shutdown().unwrap();
            }
            Err(error) => {
                fs::write(root.join("admission.txt"), format!("rejected during bootstrap: {error}\n"))
                    .unwrap();
            }
        }
    }
    assert_eq!(
        accepted,
        [true, false],
        "the frozen container must load, but a changed executable container must be rejected even with no compiled bodies"
    );
}

// Inactive catalog canaries, never production bodies or body-review evidence.
// Package admission must not depend on whether either entry is registered.
unsafe fn catalog_canary(
    _: CoreAccess<'_>,
    _: *mut hp2_abi::engine::generated::UObject,
    _: *mut hp2_abi::engine::generated::UFunction,
    _: &mut hp2_core::script_call::NativeCall<'_>,
) -> RuntimeResult<()> {
    panic!("package-table admission must not execute a body");
}

const CORE_CATALOG_ENTRY: hp2_core::script_binding::ScriptBindingDescriptor =
    hp2_core::script_binding::ScriptBindingDescriptor {
        identity: "Core.Object.BeginState",
        package_sha256: [
            0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d,
            0x86, 0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b,
        ],
        body_sha256: [0; 32],
        signature: hp2_core::script_binding::ScriptSignature {
            properties_size: 0,
            properties_align: 1,
            parms_size: 0,
            num_parms: 0,
            return_value_offset: u16::MAX,
            function_flags: 2050,
            fields: &[],
        },
        receiver_fields: &[],
        body: catalog_canary,
        entry: hp2_core::script_runtime::local_entry::<0, 1>,
    };

static CORE_ONLY_CATALOG: &[hp2_core::script_binding::ScriptBindingDescriptor] = &[CORE_CATALOG_ENTRY];
static ENGINE_CATALOG: &[hp2_core::script_binding::ScriptBindingDescriptor] =
    &[hp2_core::script_binding::ScriptBindingDescriptor {
        identity: "Engine.Actor.BeginPlay",
        package_sha256: [
            0xe6, 0xe8, 0xf3, 0xc3, 0xe6, 0xe3, 0x46, 0xbd, 0x53, 0x00, 0x8e, 0x89, 0xf1, 0x70, 0x6d, 0x7a,
            0x47, 0x19, 0x31, 0x7a, 0x34, 0xdd, 0xfb, 0x90, 0xd7, 0x30, 0x40, 0xab, 0xcf, 0x5f, 0xc2, 0x9c,
        ],
        ..CORE_CATALOG_ENTRY
    }];

#[test]
fn nonbootstrap_packages_are_authenticated_independently_of_catalog_population() {
    use hp2_core::name_owner::FindName;
    use std::io::Write;

    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let artifact = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"));
    let catalogs: [(&str, &'static [hp2_core::script_binding::ScriptBindingDescriptor]); 3] =
        [("empty", &[]), ("other-package", CORE_ONLY_CATALOG), ("same-package", ENGINE_CATALOG)];
    for (catalog_name, catalog) in catalogs {
        for (case, package_name, changed, expected) in [
            ("frozen", "Engine", false, true),
            ("changed", "Engine", true, false),
            ("unlisted-code", "Unlisted", false, false),
        ] {
            let root =
                artifact.join(format!("package-admission-{catalog_name}-{case}-{}", std::process::id()));
            assert!(!root.exists(), "use a fresh isolated fixture directory");
            fs::create_dir_all(root.join("System")).unwrap();
            fs::copy(source.join("System/Core.u"), root.join("System/Core.u")).unwrap();
            let path = root.join("System").join(format!("{package_name}.u"));
            fs::copy(source.join("System/Engine.u"), &path).unwrap();
            if changed {
                fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(&[0]).unwrap();
            }
            fs::write(root.join("System/System.ini"), "[Core.System]\nPaths=*.u\n").unwrap();
            fs::write(root.join("System/User.ini"), "").unwrap();
            // SAFETY: no extra declarations or bodies are published at bootstrap;
            // the selected canary catalog is installed explicitly below.
            let owner = unsafe {
                CoreOwner::with_native_classes_context_and_scripts(
                    CoreOptions {
                        content_profile: None,
                        data_root: root.clone(),
                        system_ini: root.join("System/System.ini"),
                        user_ini: root.join("System/User.ini"),
                        command_line: Vec::new(),
                        output,
                        log_file: None,
                    },
                    &[],
                    (),
                    &[],
                    &[],
                )
            }
            .unwrap();
            let access = owner.access();
            access.install_compiled_scripts(catalog).unwrap();
            let class = access.native_class("Package").unwrap();
            let name = access.intern_str(package_name, FindName::Add).unwrap();
            // SAFETY: canonical native Package class, live name and owner.
            let before = unsafe { access.find_object(class, ptr::null_mut(), name, true) };
            let loaded = unsafe { access.get_package_linker(&path, 0, ptr::null_mut(), None) };
            fs::write(root.join("admission.txt"), format!("{loaded:?}\n")).unwrap();
            assert_eq!(loaded.is_ok(), expected, "{catalog_name}/{case}: {loaded:?}");
            if !expected {
                assert_eq!(
                    unsafe { access.find_object(class, ptr::null_mut(), name, true) },
                    before,
                    "rejection must precede package-root publication"
                );
            }
            owner.shutdown().unwrap();
        }
    }
}
