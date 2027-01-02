//! Data-none package round trip for script-owned save mirrors.
use super::save_with_events;
use crate::EngineOwner;
use hp2_abi::engine::generated::{
    self, AActor, ALevelInfo, TArrayRaw, UField, UFunction, UGameEngine, ULevel, UObject, UProperty, UStruct,
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult},
    name_owner::FindName,
    package_archive::{GenerationInfo, PackageArchiveWriter, PackageSummary, write_package_summary},
};
use std::{fs, path::Path, ptr};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
fn wide(s: &str) -> Vec<u32> {
    s.chars().map(u32::from).chain([0]).collect()
}

fn owner(root: &Path) -> EngineOwner {
    // SAFETY: this owner only executes the trusted, locally constructed fixture scripts.
    let owner = unsafe {
        EngineOwner::new_for_script_fixtures(CoreOptions {
            content_profile: None,
            data_root: root.to_owned(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output,
            log_file: None,
        })
    }
    .unwrap();
    owner.access().set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    owner
}

unsafe fn construct(access: CoreAccess<'_>, class: &str, outer: *mut UObject, name: &str) -> *mut UObject {
    unsafe {
        access
            .construct_object(
                access.native_class(class).unwrap(),
                outer,
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
}

// Native Actor has room for these two fixture-only integer fields. Reinstall the same
// reflection in the independent reader owner, as package imports resolve native classes.
unsafe fn fields(access: CoreAccess<'_>) -> (*mut UProperty, *mut UProperty) {
    unsafe {
        let class = access.native_class("Engine.Actor").unwrap().cast::<UStruct>();
        let make = |name: &str, offset: usize| {
            let property = construct(access, "Core.IntProperty", class.cast(), name).cast::<UProperty>();
            (*property).array_dim = 1;
            (*property).element_size = 4;
            (*property).offset = offset as i32;
            (*property).property_flags = 1;
            (*property.cast::<UField>()).next = (*class).children;
            (*class).children = property.cast();
            (*property).property_link_next = (*class).property_link;
            (*class).property_link = property.cast();
            property
        };
        let live = make("FixtureLiveCount", std::mem::offset_of!(AActor, extra_tag));
        let mirror = make("FixtureSavedCount", std::mem::offset_of!(AActor, special_tag));
        (live, mirror)
    }
}

unsafe fn event(access: CoreAccess<'_>, name: &str, code: &[u8]) {
    unsafe {
        let class = access.native_class("Engine.Actor").unwrap().cast::<UStruct>();
        let function = construct(access, "Core.Function", class.cast(), name).cast::<UFunction>();
        (*function).function_flags = 2;
        (*function).return_value_offset = u16::MAX;
        (*function.cast::<UStruct>()).properties_align = 4;
        (*function.cast::<UField>()).next = (*class).children;
        (*class).children = function.cast();
        let script = &raw mut (*function.cast::<UStruct>()).script;
        array_storage::set(
            Hp2ArraySlots {
                data: &raw mut (*script).data,
                num: &raw mut (*script).num,
                max: &raw mut (*script).max,
            },
            code.len() as i32,
            1,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        ptr::copy_nonoverlapping(code.as_ptr(), (*script).data.cast::<u8>(), code.len());
    }
}

unsafe fn variable(code: &mut Vec<u8>, property: *mut UProperty) {
    code.push(generated::EX_InstanceVariable as u8);
    code.extend(unsafe { (*property.cast::<UObject>()).index }.to_le_bytes());
}

fn native_package_roots(root: &Path) {
    // Import verification requires a linker for a native class's package even
    // when the class is already registered. Empty package79 tables let the
    // loader resolve the classes through its ordinary native-object fallback.
    let constants = generated::CORE_LINKER_CONSTANTS;
    let summary = PackageSummary {
        tag: constants.file_tag as u32,
        version: constants.version as u16,
        licensee_version: constants.licensee as u16,
        package_flags: 0,
        name_count: 0,
        name_offset: 0,
        export_count: 0,
        export_offset: 0,
        import_count: 0,
        import_offset: 0,
        guid: [0; 4],
        generations: vec![GenerationInfo { export_count: 0, name_count: 0 }],
    };
    let mut writer = PackageArchiveWriter::new();
    write_package_summary(&mut writer, &summary).unwrap();
    for name in ["Core.u", "Engine.u"] {
        writer.write_to(root.join("System").join(name)).unwrap();
    }
}

#[test]
fn saved_package_contains_presave_mirror_not_postsave_live_state() {
    let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("save-lifecycle-mirror-{}", std::process::id()));
    fs::create_dir_all(root.join("System")).unwrap();
    fs::write(root.join("System/Default.ini"), "[Core.System]\nPaths=../System/*.u\n").unwrap();
    fs::write(root.join("System/DefUser.ini"), "").unwrap();
    native_package_roots(&root);
    let path = root.join("System/SaveLifecycle.u");
    let source = owner(&root);
    let access = source.access();
    let post_save_value;
    // SAFETY: all synthetic records and scripts belong to this live source owner.
    unsafe {
        let (live, mirror) = fields(access);
        let mut pre = vec![generated::EX_Let as u8];
        variable(&mut pre, mirror);
        variable(&mut pre, live);
        pre.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        event(access, "PreSaveGame", &pre);
        let mut post = vec![generated::EX_Let as u8];
        variable(&mut post, mirror);
        post.push(generated::EX_IntConst as u8);
        post.extend(99_i32.to_le_bytes());
        post.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        event(access, "PostSaveGame", &post);
        let package = construct(access, "Core.Package", ptr::null_mut(), "SaveLifecycle");
        let actor = construct(access, "Engine.Actor", package, "Player").cast::<AActor>();
        let engine = construct(access, "Engine.GameEngine", access.transient_package(), "SaveEngine")
            .cast::<UGameEngine>();
        let level =
            construct(access, "Engine.Level", access.transient_package(), "SaveWorld").cast::<ULevel>();
        let info = construct(access, "Engine.LevelInfo", access.transient_package(), "SaveInfo")
            .cast::<ALevelInfo>();
        (*info).set_b_begun_play(true);
        (*actor).level = info.cast();
        (*actor).x_level = level.cast();
        (*actor).extra_tag = 7;
        (*actor).special_tag = 0;
        (*engine).g_level = level.cast();
        let actors = &raw mut (*level).base.actors as *mut TArrayRaw;
        array_storage::set(
            Hp2ArraySlots {
                data: &raw mut (*actors).data,
                num: &raw mut (*actors).num,
                max: &raw mut (*actors).max,
            },
            1,
            size_of::<*mut AActor>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        (*actors).data.cast::<*mut AActor>().write(actor);

        save_with_events(access, engine, &mut super::save_perf::Timing::start(0), |_| {
            access.save_package(package, actor.cast(), 4, &path, None)
        })
        .unwrap();
        post_save_value = (*actor).special_tag;
    }
    source.shutdown().unwrap();

    let reader = owner(&root);
    let access = reader.access();
    // SAFETY: reflection is recreated for the reader's native Actor before loading its package.
    unsafe {
        fields(access);
        access.load_package(&path, 1).unwrap();
        let loaded = access
            .static_load_object(
                access.native_class("Engine.Actor").unwrap(),
                ptr::null_mut(),
                &wide("SaveLifecycle.Player"),
                1,
            )
            .unwrap()
            .cast::<AActor>();
        assert!(!loaded.is_null(), "saved player export exists");
        assert_eq!((*loaded).special_tag, 7, "consumer reload receives the live count copied by PreSaveGame");
        assert_eq!((*loaded).extra_tag, 7, "live source count also survives the package round trip");
    }
    assert_eq!(post_save_value, 99, "PostSaveGame changed the parent after the snapshot");
    reader.shutdown().unwrap();
}

fn artifact_root(name: &str) -> std::path::PathBuf {
    let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

/// The package bytes with the summary GUID (random for every save, blocking ones included)
/// zeroed, after checking that those bytes are the GUID the reader parses.
fn without_guid(bytes: &[u8]) -> Vec<u8> {
    const GUID: std::ops::Range<usize> = 36..52;
    let package = hp2_core::package_archive::OwnedPackage::from_bytes(bytes.to_vec()).unwrap();
    let guid = package.summary().guid.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>();
    assert_eq!(&bytes[GUID], guid.as_slice(), "summary GUID location");
    let mut masked = bytes.to_vec();
    masked[GUID].fill(0);
    masked
}

#[test]
fn threaded_writer_publishes_the_blocking_save_bytes() {
    use super::threaded::{WriterJob, WriterOutcome, spawn_writer};
    let root = artifact_root("save-thread-bytes");
    fs::create_dir_all(root.join("System")).unwrap();
    fs::write(root.join("System/Default.ini"), "[Core.System]\nPaths=../System/*.u\n").unwrap();
    fs::write(root.join("System/DefUser.ini"), "").unwrap();
    native_package_roots(&root);
    let (first, threaded, second) =
        (root.join("first/Save1.usa"), root.join("thread/Save1.usa"), root.join("second/Save1.usa"));
    for path in [&first, &threaded, &second] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    let slot_dir = threaded.parent().unwrap().to_owned();
    let source = owner(&root);
    let access = source.access();
    let image;
    // SAFETY: the package and actor are live records of this owner; saves run on this thread.
    unsafe {
        let package = construct(access, "Core.Package", ptr::null_mut(), "SaveThread");
        let actor = construct(access, "Engine.Actor", package, "Player").cast::<AActor>();
        (*actor).extra_tag = 7;
        assert!(
            access.save_package(package, actor.cast(), 4, &first, None).unwrap(),
            "first blocking save commits"
        );
        // A previous good slot (kept as `.bak`) and hub files around the writer's slot.
        fs::copy(&first, &threaded).unwrap();
        for (name, text) in [
            ("Save10.usa", "hub0"),
            ("Game0.usa", "old"),
            ("Save11.usa", "x"),
            ("Save12.usa", ""),
            ("Save13.usa", "y"),
        ] {
            fs::write(slot_dir.join(name), text).unwrap();
        }
        image = access.save_package_to_memory(package, actor.cast(), 4, &threaded, None).unwrap();
        let job = WriterJob {
            bytes: image.clone(),
            path: threaded.clone(),
            slot_dir: slot_dir.clone(),
            position: 1,
            hub_levels: 1,
        };
        assert_eq!(spawn_writer(job).unwrap().join().unwrap(), WriterOutcome::Saved);
        assert!(
            access.save_package(package, actor.cast(), 4, &second, None).unwrap(),
            "second blocking save commits"
        );
    }
    source.shutdown().unwrap();

    let (first_bytes, threaded_bytes, second_bytes) =
        (fs::read(&first).unwrap(), fs::read(&threaded).unwrap(), fs::read(&second).unwrap());
    assert_eq!(threaded_bytes, image, "the writer publishes the memory image unchanged");
    assert_eq!(
        without_guid(&threaded_bytes),
        without_guid(&second_bytes),
        "threaded save equals the following blocking save"
    );
    assert_eq!(
        without_guid(&first_bytes),
        without_guid(&threaded_bytes),
        "threaded save equals the preceding blocking save"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode(&threaded), mode(&second), "same file creation mode");
    }
    assert!(!slot_dir.join("Save.tmp").exists(), "temporary file renamed away");
    assert_eq!(
        fs::read(slot_dir.join("Save1.usa.bak")).unwrap(),
        first_bytes,
        "previous good slot kept as .bak"
    );
    assert_eq!(fs::read(slot_dir.join("Game0.usa")).unwrap(), b"hub0", "hub 0 copied over Game0");
    assert!(slot_dir.join("Save10.usa").exists(), "copied hub file stays");
    assert!(!slot_dir.join("Save11.usa").exists(), "hub file above the stack level deleted");
    assert!(
        slot_dir.join("Save12.usa").exists() && slot_dir.join("Save13.usa").exists(),
        "deletion stops at the first empty file"
    );
}

#[test]
fn threaded_writer_reports_uncommitted_and_failed_writes() {
    use super::threaded::{WriterJob, WriterOutcome};
    let root = artifact_root("save-thread-outcomes");
    // A non-empty directory where the slot should be: the rename fails after a complete write.
    let blocked = root.join("Save2.usa");
    fs::create_dir_all(&blocked).unwrap();
    fs::write(blocked.join("keep"), "x").unwrap();
    let job = |path: std::path::PathBuf| WriterJob {
        bytes: vec![1, 2, 3],
        slot_dir: root.clone(),
        path,
        position: 2,
        hub_levels: 0,
    };
    fs::write(root.join("Save20.usa"), "hub").unwrap();
    assert_eq!(job(blocked.clone()).run(), WriterOutcome::Uncommitted);
    assert!(!root.join("Save.tmp").exists(), "uncommitted temporary file removed");
    assert!(root.join("Save20.usa").exists(), "no hub-file step without a commit");
    assert!(
        matches!(job(root.join("missing/Save2.usa")).run(), WriterOutcome::Failed(_)),
        "unwritable slot fails"
    );
}
