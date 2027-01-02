use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use std::path::Path;

pub(super) fn is_saved(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("usa"))
}

fn mismatch(requested: &Path, active: &Path) -> RuntimeError {
    RuntimeError::new("save context mismatch").with_context(&format!(
        "requested {}, active {}",
        requested.display(),
        active.display()
    ))
}

pub(super) fn unresolved_error(access: CoreAccess<'_>, requested: &Path) -> RuntimeError {
    match active_root(access, requested) {
        Ok(active) => mismatch(requested, &active),
        Err(error) => error,
    }
}

fn active_root(access: CoreAccess<'_>, requested: &Path) -> RuntimeResult<std::path::PathBuf> {
    let system = access.system().map_err(|_| mismatch(requested, Path::new("<unavailable>")))?;
    // SAFETY: System is a live Core-owned record and its FString is read on the engine thread.
    let value = unsafe { std::ptr::addr_of!((*system).save_path).read_unaligned() };
    if value.num <= 0 || value.max < value.num || value.data.is_null() {
        return Err(mismatch(requested, Path::new("<unavailable>")));
    }
    // SAFETY: the validated FString owns num UTF-32 units for the life of this call.
    let units = unsafe { std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize) };
    let text =
        crate::native_path::from_utf32(units).map_err(|_| mismatch(requested, Path::new("<invalid>")))?;
    let path = if text.contains('\\') {
        std::path::PathBuf::from(text.replace('\\', "/"))
    } else {
        std::path::PathBuf::from(text)
    };
    if path.as_os_str().is_empty() {
        return Err(mismatch(requested, Path::new("<unavailable>")));
    }
    let path = crate::package_file_owner::system_path(access, &path);
    std::fs::canonicalize(&path).map_err(|_| mismatch(requested, &path))
}

pub(super) fn admit(access: CoreAccess<'_>, path: &Path) -> RuntimeResult<()> {
    if !is_saved(path) {
        return Ok(());
    }
    admit_saved(access, path)
}

pub(super) fn admit_saved(access: CoreAccess<'_>, path: &Path) -> RuntimeResult<()> {
    let active = active_root(access, path)?;
    let relative = path.strip_prefix(&active).map_err(|_| mismatch(path, &active))?;
    if !access.content_profile().is_some_and(|profile| profile.is_modded())
        && relative
            .components()
            .next()
            .is_some_and(|component| component.as_os_str().eq_ignore_ascii_case("Profiles"))
    {
        return Err(mismatch(path, &active));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::core_access::{CoreOptions, CoreOwner};
    use crate::package_archive::{PackageArchiveWriter, PackageSummary, write_package_summary};
    use std::{fs, ptr};

    #[test]
    fn saved_package_context_resolver_and_linker() {
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("save-admission-{}", std::process::id()));
        let system_dir = root.join("System");
        let save = root.join("Save");
        let foreign = save.join("Profiles/foreign");
        let outside = root.join("outside");
        for dir in [&system_dir, &save, &foreign, &outside] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(system_dir.join("Default.ini"), "[Core.System]\nPaths=../Save/*.usa\n").unwrap();
        fs::write(system_dir.join("DefUser.ini"), "").unwrap();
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
        for path in [save.join("Current.usa"), foreign.join("Foreign.usa"), outside.join("Outside.usa")] {
            writer.write_to(&path).unwrap();
        }
        let owner = CoreOwner::new(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: system_dir.join("Default.ini"),
            user_ini: system_dir.join("DefUser.ini"),
            command_line: Vec::new(),
            output: |_, _, _| Ok(()),
            log_file: Some(fs::File::create(root.join("runtime.log")).unwrap()),
        })
        .unwrap();
        let access = owner.access();
        let system = access.system().unwrap();
        let mut units = crate::native_path::path_to_units(&save).unwrap();
        units.push(0);
        // SAFETY: System is live and assign_fstring owns the resulting storage.
        unsafe {
            access.assign_fstring(ptr::addr_of_mut!((*system).save_path), &units).unwrap();
        }
        let current = save.join("Current.usa");
        assert!(super::super::package_path(access, &current).unwrap().is_some());
        // SAFETY: Core classes are initialized and the package has no exports.
        let linker =
            unsafe { super::super::get_package_linker(access, &current, 1, ptr::null_mut(), None) }.unwrap();
        let parent = unsafe { (*linker).outer.cast() };
        let native_foreign =
            std::path::PathBuf::from(foreign.join("Current.usa").to_str().unwrap().replace('/', "\\"));
        for path in [
            foreign.join("Foreign.usa"),
            outside.join("Outside.usa"),
            foreign.join("Current.usa"),
            native_foreign,
        ] {
            assert!(super::super::package_path(access, &path).is_err());
            // SAFETY: parent is the live package root of the loaded linker.
            assert!(unsafe { super::super::get_package_linker(access, &path, 1, parent, None) }.is_err());
        }
        for path in [foreign.join("Current"), foreign.join("Foreign")] {
            // Missing extensionless saved requests must not reuse a cached current linker.
            assert!(unsafe { super::super::get_package_linker(access, &path, 1, parent, None) }.is_err());
        }
        // A directory link out of the save root; Windows needs the symbolic-link privilege.
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, save.join("escape")).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&outside, save.join("escape")).unwrap();
        assert!(super::super::package_path(access, &save.join("escape/Outside.usa")).is_err());
        owner.shutdown().unwrap();
        let profile = crate::content_profile::ContentProfile::new(
            [1; 32],
            [2; 32],
            vec![crate::content_profile::ContentMod { id: "test".into(), version: "1".into() }],
            std::collections::BTreeMap::new(),
        );
        let owner = CoreOwner::new(CoreOptions {
            content_profile: Some(profile),
            data_root: root.clone(),
            system_ini: system_dir.join("Default.ini"),
            user_ini: system_dir.join("DefUser.ini"),
            command_line: Vec::new(),
            output: |_, _, _| Ok(()),
            log_file: Some(fs::File::create(root.join("modded.log")).unwrap()),
        })
        .unwrap();
        let access = owner.access();
        let system = access.system().unwrap();
        let mut units = crate::native_path::path_to_units(&foreign).unwrap();
        units.push(0);
        // SAFETY: System is live and assign_fstring owns the resulting storage.
        unsafe {
            access.assign_fstring(ptr::addr_of_mut!((*system).save_path), &units).unwrap();
        }
        assert!(super::super::package_path(access, &foreign.join("Foreign.usa")).unwrap().is_some());
        assert!(super::super::package_path(access, &current).is_err());
        assert!(
            // SAFETY: initialized Core and a package without exports.
            unsafe { super::super::get_package_linker(access, &current, 1, ptr::null_mut(), None) }.is_err()
        );
        owner.shutdown().unwrap();
    }
}
