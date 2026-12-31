//! Data-none package round trip for script-owned save mirrors.
use super::save_with_events;
use crate::EngineOwner;
use hp2_abi::engine::generated::{self, AActor, ALevelInfo, TArrayRaw, UField, UFunction, UGameEngine, ULevel, UObject, UProperty, UStruct};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult},
    name_owner::FindName,
    package_archive::{GenerationInfo, PackageArchiveWriter, PackageSummary, write_package_summary},
};
use std::{fs, path::Path, ptr};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> { Ok(()) }
fn wide(s: &str) -> Vec<u32> { s.chars().map(u32::from).chain([0]).collect() }

fn owner(root: &Path) -> EngineOwner {
    // SAFETY: this owner only executes the trusted, locally constructed fixture scripts.
    let owner = unsafe { EngineOwner::new_for_script_fixtures(CoreOptions {
        content_profile: None,
        data_root: root.to_owned(), system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"), command_line: Vec::new(), output, log_file: None,
    }) }.unwrap();
    owner.access().set_process_mode(CoreProcessMode { is_client: true, is_scriptable: true, ..CoreProcessMode::default() });
    owner
}

unsafe fn construct(access: CoreAccess<'_>, class: &str, outer: *mut UObject, name: &str) -> *mut UObject {
    unsafe { access.construct_object(access.native_class(class).unwrap(), outer,
        access.intern_str(name, FindName::Add).unwrap(), 4, ptr::null_mut()).unwrap() }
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
        array_storage::set(Hp2ArraySlots { data: &raw mut (*script).data, num: &raw mut (*script).num,
            max: &raw mut (*script).max }, code.len() as i32, 1, ptr::null(), array_storage::system_allocator()).unwrap();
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
        name_count: 0, name_offset: 0,
        export_count: 0, export_offset: 0,
        import_count: 0, import_offset: 0,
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
        let engine = construct(access, "Engine.GameEngine", access.transient_package(), "SaveEngine").cast::<UGameEngine>();
        let level = construct(access, "Engine.Level", access.transient_package(), "SaveWorld").cast::<ULevel>();
        let info = construct(access, "Engine.LevelInfo", access.transient_package(), "SaveInfo").cast::<ALevelInfo>();
        (*info).set_b_begun_play(true);
        (*actor).level = info.cast();
        (*actor).x_level = level.cast();
        (*actor).extra_tag = 7;
        (*actor).special_tag = 0;
        (*engine).g_level = level.cast();
        let actors = &raw mut (*level).base.actors as *mut TArrayRaw;
        array_storage::set(Hp2ArraySlots { data: &raw mut (*actors).data, num: &raw mut (*actors).num,
            max: &raw mut (*actors).max }, 1, size_of::<*mut AActor>() as i32, ptr::null(), array_storage::system_allocator()).unwrap();
        (*actors).data.cast::<*mut AActor>().write(actor);

        save_with_events(access, engine, &mut super::save_perf::Timing::start(0), |_| {
            access.save_package(package, actor.cast(), 4, &path, None)
        }).unwrap();
        post_save_value = (*actor).special_tag;
    }
    source.shutdown().unwrap();

    let reader = owner(&root);
    let access = reader.access();
    // SAFETY: reflection is recreated for the reader's native Actor before loading its package.
    unsafe {
        fields(access);
        access.load_package(&path, 1).unwrap();
        let loaded = access.static_load_object(access.native_class("Engine.Actor").unwrap(), ptr::null_mut(),
            &wide("SaveLifecycle.Player"), 1).unwrap().cast::<AActor>();
        assert!(!loaded.is_null(), "saved player export exists");
        assert_eq!((*loaded).special_tag, 7, "consumer reload receives the live count copied by PreSaveGame");
        assert_eq!((*loaded).extra_tag, 7, "live source count also survives the package round trip");
    }
    assert_eq!(post_save_value, 99, "PostSaveGame changed the parent after the snapshot");
    reader.shutdown().unwrap();
}
