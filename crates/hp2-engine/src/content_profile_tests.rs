use super::*;
use hp2_core::content_profile::hex_digest;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture {
    root: PathBuf,
    user: PathBuf,
    base: VerifiedRetail,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let artifacts =
            std::env::var_os("HP2_ARTIFACT_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let root = artifacts.join(format!(
            "content-admission-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let data = root.join("retail");
        let user = root.join("user");
        fs::create_dir_all(data.join("System")).unwrap();
        fs::create_dir(&user).unwrap();
        // A minimal indexed fixture tests admission, not retail launch qualification.
        let bytes = b"abc";
        fs::write(data.join("System/Default.ini"), bytes).unwrap();
        let hash = hex_digest(&digest(bytes));
        fs::write(data.join("overlay-manifest.json"), format!(r#"{{"schema_version":3,"profile":"retail-only","entries":[{{"path":"System/Default.ini","size":3,"sha256":"{hash}"}}]}}"#)).unwrap();
        fs::write(data.join("overlay-checksums.txt"), format!("System/Default.ini\t3\t{hash}\n")).unwrap();
        let outcome = hp2_bootstrap_paths::bootstrap_paths::validate(data.as_os_str().as_encoded_bytes());
        assert!(outcome.success, "{}", String::from_utf8_lossy(&outcome.text[1]));
        Self { root, user, base: outcome.verified_retail.expect("fully verified index token") }
    }
    fn selected(&self, name: &str, text: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("mod.ini"), text).unwrap();
        path
    }
    fn load(&self, roots: &[PathBuf]) -> RuntimeResult<LoadedContent> {
        LoadedContent::load(self.base.clone(), roots, &self.user)
    }
}
fn manifest(id: &str, body: &str) -> String {
    format!("[Mod]\nschema_version=1\nid={id}\nversion=1\n{body}\n")
}
fn rejection(result: RuntimeResult<LoadedContent>) -> String {
    result.err().expect("admission must reject").to_string()
}

#[test]
fn explicit_sorted_selection_composes_disjoint_fields_and_canonical_semantics() {
    let fixture = Fixture::new();
    let horizontal =
        fixture.selected("horizontal", &manifest("z-horizontal", "[Flipendo]\nhorizontal_scale=2"));
    let vertical = fixture.selected("vertical", &manifest("a-vertical", "[Flipendo]\nvertical_scale=1.5"));
    let plain = fixture.load(&[]).unwrap();
    assert!(plain.profile().mods().is_empty());
    assert_eq!(plain.tuning, FlipendoTuning::default());
    let loaded = fixture.load(&[horizontal.clone(), vertical.clone()]).unwrap();
    assert_eq!(
        loaded.profile().mods().iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
        ["a-vertical", "z-horizontal"]
    );
    assert_eq!(loaded.tuning, FlipendoTuning { horizontal_scale: 2.0, vertical_scale: 1.5 });
    assert_ne!(plain.profile().fingerprint(), loaded.profile().fingerprint());
    assert_eq!(plain.profile().base_identity(), loaded.profile().base_identity());
    let reverse = fixture.load(&[vertical.clone(), horizontal.clone()]).unwrap();
    assert_eq!(loaded.profile().fingerprint(), reverse.profile().fingerprint());
    fs::write(horizontal.join("mod.ini"), "# changed formatting\n[mod]\nversion = 1\nid = z-horizontal\nschema_version = 1\n[FLIPENDO]\nhorizontal_scale = 2.0 ; comment\n").unwrap();
    assert_eq!(
        loaded.profile().fingerprint(),
        fixture.load(&[horizontal.clone(), vertical.clone()]).unwrap().profile().fingerprint()
    );
    fs::write(horizontal.join("mod.ini"), manifest("z-horizontal", "[Flipendo]\nhorizontal_scale=3"))
        .unwrap();
    assert_ne!(
        loaded.profile().fingerprint(),
        fixture.load(&[horizontal, vertical]).unwrap().profile().fingerprint()
    );
}

#[test]
fn save_identity_survives_relocation_and_tracks_effective_semantics() {
    let fixture = Fixture::new();
    let text = manifest("portable", "[Flipendo]\nhorizontal_scale=2");
    let selected = fixture.selected("original-mod", &text);
    let original = fixture.load(std::slice::from_ref(&selected)).unwrap();
    let moved_data = fixture.root.join("moved-retail");
    let moved_user = fixture.root.join("moved-user");
    fs::create_dir_all(moved_data.join("System")).unwrap();
    fs::create_dir(&moved_user).unwrap();
    for name in ["System/Default.ini", "overlay-manifest.json", "overlay-checksums.txt"] {
        fs::copy(fixture.base.root().join(name), moved_data.join(name)).unwrap();
    }
    let moved_mod = fixture.selected("moved-mod", &text);
    let admitted = hp2_bootstrap_paths::bootstrap_paths::validate(moved_data.as_os_str().as_encoded_bytes());
    assert!(admitted.success);
    let base = admitted.verified_retail.unwrap();
    let moved = LoadedContent::load(base.clone(), std::slice::from_ref(&moved_mod), &moved_user).unwrap();
    assert_eq!(original.profile().fingerprint(), moved.profile().fingerprint());
    assert_eq!(original.profile().base_identity(), moved.profile().base_identity());
    fs::write(
        moved_mod.join("mod.ini"),
        manifest("portable", "[Flipendo]\nhorizontal_scale=2.0\nvertical_scale=1"),
    )
    .unwrap();
    assert_eq!(
        moved.profile().fingerprint(),
        LoadedContent::load(base.clone(), std::slice::from_ref(&moved_mod), &moved_user)
            .unwrap()
            .profile()
            .fingerprint()
    );
    fs::write(moved_mod.join("mod.ini"), text.replace("\nversion=1\n", "\nversion=2\n")).unwrap();
    assert_ne!(
        moved.profile().fingerprint(),
        LoadedContent::load(base.clone(), std::slice::from_ref(&moved_mod), &moved_user)
            .unwrap()
            .profile()
            .fingerprint()
    );
    let mut zero_fingerprints = Vec::with_capacity(2);
    for zero in ["0", "-0"] {
        fs::write(
            moved_mod.join("mod.ini"),
            manifest("portable", &format!("[Flipendo]\nhorizontal_scale={zero}")),
        )
        .unwrap();
        let loaded =
            LoadedContent::load(base.clone(), std::slice::from_ref(&moved_mod), &moved_user).unwrap();
        zero_fingerprints.push(loaded.profile().fingerprint().to_owned());
    }
    assert_ne!(zero_fingerprints[0], zero_fingerprints[1], "admitted f32 sign bits are save semantics");
    fs::write(moved_mod.join("mod.ini"), &text).unwrap();
    fs::write(moved_data.join("System/Default.ini"), b"abd").unwrap();
    let hash = hex_digest(&digest(b"abd"));
    fs::write(moved_data.join("overlay-manifest.json"), format!(r#"{{"schema_version":3,"profile":"retail-only","entries":[{{"path":"System/Default.ini","size":3,"sha256":"{hash}"}}]}}"#)).unwrap();
    fs::write(moved_data.join("overlay-checksums.txt"), format!("System/Default.ini\t3\t{hash}\n")).unwrap();
    let changed = hp2_bootstrap_paths::bootstrap_paths::validate(moved_data.as_os_str().as_encoded_bytes());
    assert!(changed.success);
    let changed = LoadedContent::load(changed.verified_retail.unwrap(), &[moved_mod], &moved_user).unwrap();
    assert_ne!(original.profile().base_identity(), changed.profile().base_identity());
    assert_ne!(original.profile().fingerprint(), changed.profile().fingerprint());
}

#[test]
fn rejects_ambiguous_ownership_even_when_values_match() {
    let fixture = Fixture::new();
    let first = fixture.selected("first", &manifest("first", "[Flipendo]\nhorizontal_scale=2"));
    let second = fixture.selected("second", &manifest("second", "[Flipendo]\nhorizontal_scale=2"));
    let error = rejection(fixture.load(&[first.clone(), second.clone()])).replace('\\', "/");
    for expected in
        ["Flipendo.horizontal_scale", "mod first", "mod second", "first/mod.ini", "second/mod.ini"]
    {
        assert!(error.contains(expected), "{error}");
    }
    assert!(rejection(fixture.load(&[first.clone(), first])).contains("duplicate canonical root"));
    fs::write(second.join("mod.ini"), manifest("first", "[Flipendo]\nvertical_scale=1")).unwrap();
    assert!(rejection(fixture.load(&[fixture.root.join("first"), second])).contains("duplicate id first"));
    let assets_a = fixture
        .selected("assets-a", &manifest("assets-a", "[TexturePackage.MenuArt]\nfile=Textures/MenuArt.utx"));
    let assets_b = fixture
        .selected("assets-b", &manifest("assets-b", "[TexturePackage.menuart]\nfile=Textures/MenuArt.utx"));
    assert!(rejection(fixture.load(&[assets_a, assets_b])).contains("conflicts"));
}

#[test]
fn rejects_bad_schema_fields_and_values_without_permissive_ini_fallback() {
    let fixture = Fixture::new();
    let path = fixture.selected("candidate", &manifest("candidate", "[Flipendo]\nhorizontal_scale=1"));
    let cases = [
        ("[Mod]\nschema_version=1\nid=candidate\nversion=1", "contribution"),
        ("[Mod]\nid=candidate\nversion=1\n[Flipendo]\nhorizontal_scale=1", "schema_version"),
        (
            "[Mod]\nschema_version=2\nid=candidate\nversion=1\n[Flipendo]\nhorizontal_scale=1",
            "schema_version",
        ),
        ("[Mod]\nschema_version=1\nid=Candidate\nversion=1\n[Flipendo]\nhorizontal_scale=1", "Mod.id"),
        ("[Mod]\nschema_version=1\nid=candidate\nversion=\n[Flipendo]\nhorizontal_scale=1", "Mod.version"),
        (
            "[Mod]\nschema_version=1\nid=candidate\nversion=1\nextra=x\n[Flipendo]\nhorizontal_scale=1",
            "unknown key",
        ),
        ("[Mod]\nschema_version=1\nid=candidate\nversion=1\n[Unknown]\nx=1", "unknown section"),
        ("[Mod]\nschema_version=1\nid=candidate\nID=other\nversion=1", "duplicate key"),
        ("[Mod]\nschema_version=1\nid=candidate\nversion=1\n[mod]", "duplicate section"),
        ("[Mod]\nschema_version=1\nid=candidate\nversion=1\nmalformed", "malformed entry"),
    ];
    for (text, expected) in cases {
        fs::write(path.join("mod.ini"), text).unwrap();
        let error = rejection(fixture.load(std::slice::from_ref(&path))).replace('\\', "/");
        assert!(error.contains(expected) && error.contains("candidate/mod.ini"), "{text}: {error}");
    }
    for value in ["NaN", "inf", "-inf", "-0.01", "10.01", "1e99", "oops"] {
        fs::write(
            path.join("mod.ini"),
            manifest("candidate", &format!("[Flipendo]\nhorizontal_scale={value}")),
        )
        .unwrap();
        assert!(rejection(fixture.load(std::slice::from_ref(&path))).contains("Flipendo.horizontal_scale"));
    }
    for value in ["0", "10"] {
        fs::write(
            path.join("mod.ini"),
            manifest("candidate", &format!("[Flipendo]\nvertical_scale={value}")),
        )
        .unwrap();
        assert_eq!(
            fixture.load(std::slice::from_ref(&path)).unwrap().tuning.vertical_scale,
            value.parse::<f32>().unwrap()
        );
    }
}

#[test]
fn protects_retail_and_active_user_roots_in_both_directions() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.base.root().join("nested")).unwrap();
    fs::create_dir(fixture.user.join("nested")).unwrap();
    for path in [
        fixture.root.clone(),
        fixture.base.root().to_owned(),
        fixture.base.root().join("nested"),
        fixture.user.clone(),
        fixture.user.join("nested"),
    ] {
        assert!(rejection(fixture.load(&[path])).contains("overlaps protected root"));
    }
}

#[test]
fn referenced_files_reject_traversal_symlinks_and_wrong_case() {
    let fixture = Fixture::new();
    let root = fixture.selected("paths", &manifest("paths", "[Flipendo]\nhorizontal_scale=1"));
    fs::create_dir(root.join("Textures")).unwrap();
    fs::write(root.join("Textures/A.utx"), b"owned path-policy fixture").unwrap();
    assert_eq!(checked_file(&root, "Textures/A.utx").unwrap(), root.join("Textures/A.utx"));
    for path in [
        "",
        "/Textures/A.utx",
        "Textures//A.utx",
        "./Textures/A.utx",
        "Textures/../mod.ini",
        "Textures\\A.utx",
        "Textures/a.utx",
        "Textures/A.utx\0",
    ] {
        assert!(checked_file(&root, path).is_err(), "{path:?}");
    }
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};
    symlink_dir(root.join("Textures"), root.join("Linked")).unwrap();
    assert!(checked_file(&root, "Linked/A.utx").unwrap_err().contains("symlink"));
    fs::remove_file(root.join("mod.ini")).unwrap();
    symlink_file(root.join("Textures/A.utx"), root.join("mod.ini")).unwrap();
    assert!(rejection(fixture.load(&[root])).contains("symlink"));
}

#[test]
#[ignore = "requires fully verified retail HP2_CORE_DATA_ROOT"]
fn indexed_textures_reject_guid_shape_and_unsupported_exports() {
    use hp2_core::package_archive::{PackageArchiveWriter, write_package_summary};
    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("verified retail source"));
    let verified = hp2_bootstrap_paths::bootstrap_paths::validate(source.as_os_str().as_encoded_bytes());
    assert!(verified.success, "{}", String::from_utf8_lossy(&verified.text[1]));
    let verified = verified.verified_retail.expect("retail-only verified index");
    let mut fixture = Fixture::new();
    let mut entries = fixture.base.entries().to_vec();
    fs::create_dir(fixture.base.root().join("Textures")).unwrap();
    for name in ["GenFX", "Liquids", "HP_Scripted"] {
        let path = format!("Textures/{name}.utx");
        let bytes = fs::read(verified.root().join(&path)).unwrap();
        fs::write(fixture.base.root().join(&path), &bytes).unwrap();
        entries.push(VerifiedRetailEntry { path, size: bytes.len() as u64, sha256: digest(&bytes) });
    }
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let mut manifest_text = String::from(r#"{"schema_version":3,"profile":"retail-only","entries":["#);
    let mut checksums = String::new();
    for (index, entry) in entries.iter().enumerate() {
        if index != 0 {
            manifest_text.push(',');
        }
        let hash = hex_digest(&entry.sha256);
        manifest_text
            .push_str(&format!(r#"{{"path":"{}","size":{},"sha256":"{hash}"}}"#, entry.path, entry.size));
        checksums.push_str(&format!("{}\t{}\t{hash}\n", entry.path, entry.size));
    }
    manifest_text.push_str("]}");
    fs::write(fixture.base.root().join("overlay-manifest.json"), manifest_text).unwrap();
    fs::write(fixture.base.root().join("overlay-checksums.txt"), checksums).unwrap();
    let outcome =
        hp2_bootstrap_paths::bootstrap_paths::validate(fixture.base.root().as_os_str().as_encoded_bytes());
    assert!(outcome.success, "{}", String::from_utf8_lossy(&outcome.text[1]));
    fixture.base = outcome.verified_retail.unwrap();
    let selected = fixture.selected(
        "textures",
        &manifest("texture-proof", "[TexturePackage.GenFX]\nfile=Textures/replacement.utx"),
    );
    fs::create_dir(selected.join("Textures")).unwrap();
    let replacement = selected.join("Textures/replacement.utx");
    let original = OwnedPackage::open(fixture.base.root().join("Textures/GenFX.utx")).unwrap();
    fs::write(&replacement, original.bytes()).unwrap();
    let first = fixture.load(std::slice::from_ref(&selected)).unwrap();
    let mut bytes = original.bytes().to_vec();
    let (row, export) = original
        .exports()
        .iter()
        .enumerate()
        .find(|(_, value)| {
            original.name_text(value.object_name).is_some_and(|name| ascii_name(name, b"Palette44"))
        })
        .unwrap();
    let mut palette = original.export_archive(row).unwrap();
    let terminator = palette.read_compact_index().unwrap();
    assert!(original.name_text(terminator).is_some_and(|name| ascii_name(name, b"None")));
    assert_eq!(palette.read_compact_index().unwrap(), 256);
    let color_offset = export.serial_offset as usize + palette.tell();
    bytes[color_offset] ^= 1;
    fs::write(&replacement, &bytes).unwrap();
    let changed = fixture.load(std::slice::from_ref(&selected)).unwrap();
    assert_ne!(
        first.profile().fingerprint(),
        changed.profile().fingerprint(),
        "changed palette bytes must affect save identity"
    );
    let mut summary = original.summary().clone();
    summary.guid[0] ^= 1;
    let mut writer = PackageArchiveWriter::new();
    write_package_summary(&mut writer, &summary).unwrap();
    bytes[..writer.bytes().len()].copy_from_slice(writer.bytes());
    fs::write(&replacement, &bytes).unwrap();
    assert!(rejection(fixture.load(std::slice::from_ref(&selected))).contains("GUID differs"));
    for (old, new, expected) in [
        (b"Dot_C".as_slice(), b"Dot_Z".as_slice(), "object paths/classes differ"),
        (b"Dot_A".as_slice(), b"Dot_C".as_slice(), "duplicate exported object path"),
    ] {
        let mut bytes = original.bytes().to_vec();
        let name = original.names().iter().find(|name| ascii_name(&name.text, old)).unwrap();
        let range = name.offset as usize..name.end_offset as usize;
        let relative = bytes[range.clone()].windows(old.len()).position(|window| window == old).unwrap();
        let offset = range.start + relative;
        bytes[offset..offset + old.len()].copy_from_slice(new);
        fs::write(&replacement, bytes).unwrap();
        assert!(rejection(fixture.load(std::slice::from_ref(&selected))).contains(expected));
    }
    for name in ["Liquids", "HP_Scripted"] {
        fs::copy(fixture.base.root().join(format!("Textures/{name}.utx")), &replacement).unwrap();
        fs::write(
            selected.join("mod.ini"),
            manifest("texture-proof", &format!("[TexturePackage.{name}]\nfile=Textures/replacement.utx")),
        )
        .unwrap();
        let error = rejection(fixture.load(std::slice::from_ref(&selected)));
        assert!(
            error.contains("only Core.Package, Engine.Texture and Engine.Palette")
                && error.contains("textures/mod.ini"),
            "{error}"
        );
    }
    for name in ["HGame", "Core", "Adv1Willow"] {
        fs::write(
            selected.join("mod.ini"),
            manifest("texture-proof", &format!("[TexturePackage.{name}]\nfile=Textures/replacement.utx")),
        )
        .unwrap();
        assert!(rejection(fixture.load(std::slice::from_ref(&selected))).contains("existing indexed .utx"));
    }
    fs::write(selected.join("Textures/replacement.u"), original.bytes()).unwrap();
    fs::write(
        selected.join("mod.ini"),
        manifest("texture-proof", "[TexturePackage.GenFX]\nfile=Textures/replacement.u"),
    )
    .unwrap();
    assert!(rejection(fixture.load(std::slice::from_ref(&selected))).contains("file must be a .utx"));
}
