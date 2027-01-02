//! Private save namespace selection and immutable content records.

use crate::{
    content_profile::{CONTENT_SCHEMA_VERSION, ContentProfile, SAVE_SCHEMA_VERSION},
    core_access::{RuntimeError, RuntimeResult},
};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

fn error(path: &Path, detail: &str) -> RuntimeError {
    RuntimeError::new("Unable to select content save profile")
        .with_context(&format!("{}: {detail}", path.display()))
}

fn directory(path: &Path) -> RuntimeResult<bool> {
    match fs::create_dir(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(path).map_err(|e| error(path, &e.to_string()))?;
            if !metadata.file_type().is_dir() {
                return Err(error(path, "expected a directory, not a symlink or other file"));
            }
            Ok(false)
        }
        Err(e) => Err(error(path, &e.to_string())),
    }
}

// Canonical records are deliberately read-only: any byte difference is a mismatch.
// Hex UTF-8 preserves every admitted version without INI quoting/comment ambiguity.
fn record(profile: &ContentProfile) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut result = format!(
        "[Content]\ncontent_schema={CONTENT_SCHEMA_VERSION}\nsave_schema={SAVE_SCHEMA_VERSION}\nfingerprint={}\nbase_identity={}\n",
        profile.fingerprint(),
        profile.base_identity()
    );
    let mut mods: Vec<_> = profile.mods().iter().collect();
    mods.sort_by(|a, b| a.id.cmp(&b.id));
    for (index, selected) in mods.iter().enumerate() {
        write!(result, "mod_{index}_id={}\nmod_{index}_version_hex=", selected.id)
            .expect("writing to a string cannot fail");
        for byte in selected.version.as_bytes() {
            write!(result, "{byte:02x}").expect("writing to a string cannot fail");
        }
        result.push('\n');
    }
    result.into_bytes()
}

pub(super) fn select(base: PathBuf, profile: Option<&ContentProfile>) -> RuntimeResult<PathBuf> {
    let Some(profile) = profile.filter(|profile| profile.is_modded()) else {
        return Ok(base);
    };
    fs::create_dir_all(&base).map_err(|e| error(&base, &e.to_string()))?;
    let profiles = base.join("Profiles");
    directory(&profiles)?;
    let root = profiles.join(profile.fingerprint());
    let created = directory(&root)?;
    let metadata = root.join("content.ini");
    let expected = record(profile);
    if created {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&metadata)
            .map_err(|e| error(&metadata, &e.to_string()))?;
        file.write_all(&expected).map_err(|e| error(&metadata, &e.to_string()))?;
    } else {
        let info = fs::symlink_metadata(&metadata)
            .map_err(|e| error(&metadata, &format!("missing or inaccessible content record: {e}")))?;
        if !info.file_type().is_file() {
            return Err(error(&metadata, "content record is not a regular file (symlinks are forbidden)"));
        }
        let actual = fs::read(&metadata).map_err(|e| error(&metadata, &e.to_string()))?;
        if actual != expected {
            return Err(error(&metadata, "content record mismatch"));
        }
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content_profile::ContentMod;
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicUsize, Ordering},
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("hp2-profile-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    fn profile(hash: u8, base: u8, version: &str) -> ContentProfile {
        ContentProfile::new(
            [hash; 32],
            [base; 32],
            vec![ContentMod { id: "example".into(), version: version.into() }],
            BTreeMap::new(),
        )
    }
    #[test]
    fn content_save_profile_namespace_and_relocation() {
        let temp = Temp::new();
        let base = temp.0.join("Save");
        assert_eq!(select(base.clone(), None).unwrap(), base);
        let empty = ContentProfile::new([0; 32], [0; 32], vec![], BTreeMap::new());
        assert_eq!(select(base.clone(), Some(&empty)).unwrap(), base);
        assert!(!base.exists());
        let a = profile(1, 2, "v; =\"é");
        let b = profile(3, 2, "v; =\"é");
        let first = select(base.clone(), Some(&a)).unwrap();
        assert_ne!(first, select(base.clone(), Some(&b)).unwrap());
        assert_eq!(first, select(base.clone(), Some(&a)).unwrap());
        let copied = temp.0.join("copied/Profiles").join(a.fingerprint());
        fs::create_dir_all(&copied).unwrap();
        fs::copy(first.join("content.ini"), copied.join("content.ini")).unwrap();
        assert_eq!(select(temp.0.join("copied"), Some(&a)).unwrap(), copied);
    }
    #[test]
    fn content_save_profile_rejects_inconsistent_and_missing_records() {
        let temp = Temp::new();
        let base = temp.0.join("Save");
        let p = profile(1, 2, "version");
        let root = select(base.clone(), Some(&p)).unwrap();
        let file = root.join("content.ini");
        let original = fs::read(&file).unwrap();
        for field in [
            "content_schema=1",
            "save_schema=1",
            p.fingerprint(),
            p.base_identity(),
            "example",
            "76657273696f6e",
        ] {
            let changed =
                String::from_utf8(original.clone()).unwrap().replacen(field, "changed", 1).into_bytes();
            fs::write(&file, &changed).unwrap();
            assert!(select(base.clone(), Some(&p)).is_err(), "field {field}");
            assert_eq!(fs::read(&file).unwrap(), changed);
        }
        fs::remove_file(&file).unwrap();
        fs::write(root.join("user.usa"), b"untouched").unwrap();
        assert!(select(base, Some(&p)).is_err());
        assert_eq!(fs::read(root.join("user.usa")).unwrap(), b"untouched");
        assert!(!file.exists());
    }
    /// Windows distinguishes directory and file links, removes a directory link as a
    /// directory, and needs the symbolic-link privilege to create either.
    #[test]
    fn content_save_profile_rejects_symlink_components() {
        #[cfg(windows)]
        use std::{
            fs::remove_dir as remove_dir_link,
            os::windows::fs::{symlink_dir, symlink_file},
        };
        #[cfg(unix)]
        use std::{
            fs::remove_file as remove_dir_link,
            os::unix::fs::{symlink as symlink_dir, symlink as symlink_file},
        };
        let temp = Temp::new();
        let outside = temp.0.join("outside");
        fs::create_dir(&outside).unwrap();
        let p = profile(1, 2, "v");
        let base = temp.0.join("Save");
        fs::create_dir(&base).unwrap();
        symlink_dir(&outside, base.join("Profiles")).unwrap();
        assert!(select(base.clone(), Some(&p)).is_err());
        remove_dir_link(base.join("Profiles")).unwrap();
        fs::create_dir(base.join("Profiles")).unwrap();
        let root = base.join("Profiles").join(p.fingerprint());
        symlink_dir(&outside, &root).unwrap();
        assert!(select(base.clone(), Some(&p)).is_err());
        remove_dir_link(&root).unwrap();
        fs::create_dir(&root).unwrap();
        symlink_file(outside.join("record"), root.join("content.ini")).unwrap();
        assert!(select(base, Some(&p)).is_err());
        assert!(!outside.join("record").exists());
    }
}
