//! Original-VM witnesses for the three ambiguous recovered retail functions.
use std::{cell::RefCell, fs, path::PathBuf, ptr};

use hp2_abi::engine::generated::{
    AActor, ALevelInfo, TArrayRaw, UClass, UFunction, ULevel, UObject, UProperty,
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult},
    name_owner::FindName,
    sha256::{self, Sha256Context},
};

mod console;
mod harry_cast;
mod quidditch;

thread_local! {
    static LOGS: RefCell<Vec<(i32, Vec<u32>)>> = const { RefCell::new(Vec::new()) };
}
fn output(_: CoreAccess<'_>, category: i32, text: &[u32]) -> RuntimeResult<()> {
    LOGS.with(|logs| logs.borrow_mut().push((category, text.to_vec())));
    Ok(())
}
pub(super) fn take_logs() -> Vec<(i32, Vec<u32>)> {
    LOGS.with(|logs| std::mem::take(&mut *logs.borrow_mut()))
}
pub(super) fn wide(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).chain([0]).collect()
}

pub(super) struct Fixture {
    owner: crate::EngineOwner,
    world: *mut ULevel,
    info: *mut ALevelInfo,
}
impl Fixture {
    pub(super) fn new(label: &str) -> Self {
        let data =
            PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
        let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"))
            .join(format!("source-cfg-{label}-{}", std::process::id()));
        assert!(!root.exists(), "fresh private source witness root");
        fs::create_dir_all(root.join("System")).unwrap();
        for entry in fs::read_dir(data.join("System")).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                let destination = root.join("System").join(entry.file_name());
                if entry.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".u") {
                    crate::fixture_assets::stage(fs::canonicalize(entry.path()).unwrap(), destination)
                        .unwrap();
                } else {
                    fs::copy(entry.path(), destination).unwrap();
                }
            }
        }
        for directory in ["Maps", "Textures", "Sounds", "Music"] {
            let source = data.join(directory);
            if source.is_dir() {
                crate::fixture_assets::stage(fs::canonicalize(source).unwrap(), root.join(directory))
                    .unwrap();
            }
        }
        for (file, expected) in [
            ("Core.u", "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
            ("Engine.u", "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
            ("HGame.u", "cd0c8b849c8fab45290849f8ac14469536d468785f45aac74dd0241fba871ce3"),
        ] {
            let bytes = fs::read(root.join("System").join(file)).unwrap();
            let mut state = std::mem::MaybeUninit::<Sha256Context>::uninit();
            let mut digest = [0u8; 32];
            // SAFETY: the state/output sizes and the verified retail package lengths fit this hash ABI.
            unsafe {
                sha256::init(state.as_mut_ptr());
                sha256::update(state.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
                sha256::final_digest(digest.as_mut_ptr(), state.as_mut_ptr());
            }
            assert_eq!(
                digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
                expected,
                "frozen {file}"
            );
        }
        let owner = unsafe {
            crate::EngineOwner::new_for_script_reference(CoreOptions {
                content_profile: None,
                data_root: root.clone(),
                system_ini: root.join("System/Default.ini"),
                user_ini: root.join("System/DefUser.ini"),
                command_line: Vec::new(),
                output,
                log_file: None,
            })
        }
        .unwrap();
        let access = owner.access();
        access.set_process_mode(CoreProcessMode {
            is_client: true,
            is_scriptable: true,
            ..CoreProcessMode::default()
        });
        // SAFETY: these are ordinary indexed objects owned by the reference engine.
        let world = unsafe {
            access
                .construct_object(
                    access.native_class("Engine.Level").unwrap(),
                    access.transient_package(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap()
        }
        .cast::<ULevel>();
        let info = unsafe {
            access
                .construct_object(
                    access.native_class("Engine.LevelInfo").unwrap(),
                    world.cast(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap()
        }
        .cast::<ALevelInfo>();
        unsafe {
            (*info).set_b_begun_play(true);
        }
        let fixture = Self { owner, world, info };
        unsafe {
            fixture.publish_actor(info.cast());
        }
        take_logs();
        fixture
    }
    pub(super) fn access(&self) -> CoreAccess<'_> {
        self.owner.access()
    }
    pub(super) unsafe fn class(&self, path: &str) -> *mut UClass {
        let access = self.access();
        let class = unsafe {
            access.static_load_class(access.native_class("Object").unwrap(), ptr::null_mut(), &wide(path), 1)
        }
        .unwrap();
        assert!(!class.is_null(), "{path}");
        class
    }
    pub(super) unsafe fn make(&self, path: &str) -> *mut UObject {
        let access = self.access();
        let class = unsafe { self.class(path) };
        let object =
            unsafe { access.construct_object(class, self.world.cast(), 0, 0, ptr::null_mut()) }.unwrap();
        if unsafe {
            hp2_core::object_model::is_child_of(
                class.cast(),
                access.native_class("Engine.Actor").unwrap().cast(),
            )
        } {
            unsafe {
                self.publish_actor(object.cast());
            }
        }
        object
    }
    unsafe fn publish_actor(&self, actor: *mut AActor) {
        unsafe {
            (*actor).level = self.info.cast();
            (*actor).x_level = self.world.cast();
            (*actor).region.zone = self.info.cast();
            let array = ptr::addr_of_mut!((*self.world).base.actors).cast::<TArrayRaw>();
            let index = array_storage::add(
                Hp2ArraySlots {
                    data: &raw mut (*array).data,
                    num: &raw mut (*array).num,
                    max: &raw mut (*array).max,
                },
                1,
                size_of::<*mut AActor>() as i32,
                ptr::null(),
                array_storage::system_allocator(),
            )
            .unwrap();
            (*array).data.cast::<*mut AActor>().add(index as usize).write_unaligned(actor);
        }
    }
    pub(super) unsafe fn function(&self, path: &str) -> *mut UFunction {
        let access = self.access();
        let function = unsafe {
            access.static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &wide(path),
                1,
            )
        }
        .unwrap()
        .cast::<UFunction>();
        assert!(!function.is_null(), "{path}");
        function
    }
    pub(super) unsafe fn address(&self, object: *mut UObject, name: &str, kind: &str) -> *mut u8 {
        assert!(!object.is_null());
        let slot = unsafe { self.access().property_slot((*object).class.cast(), name, kind) }
            .unwrap()
            .unwrap_or_else(|| panic!("missing {kind} {name}"));
        assert!(slot.offset >= 0);
        unsafe { object.cast::<u8>().add(slot.offset as usize) }
    }
    pub(super) unsafe fn read<T: Copy>(&self, object: *mut UObject, name: &str, kind: &str) -> T {
        unsafe { self.address(object, name, kind).cast::<T>().read_unaligned() }
    }
    pub(super) unsafe fn write<T: Copy>(&self, object: *mut UObject, name: &str, kind: &str, value: T) {
        unsafe {
            self.address(object, name, kind).cast::<T>().write_unaligned(value);
        }
    }
    pub(super) unsafe fn flag(&self, object: *mut UObject, name: &str) -> bool {
        let slot = unsafe { self.access().property_slot((*object).class.cast(), name, "BoolProperty") }
            .unwrap()
            .unwrap();
        unsafe {
            object.cast::<u8>().add(slot.offset as usize).cast::<u32>().read_unaligned() & slot.bit_mask != 0
        }
    }
    pub(super) unsafe fn set_flag(&self, object: *mut UObject, name: &str, value: bool) {
        let slot = unsafe { self.access().property_slot((*object).class.cast(), name, "BoolProperty") }
            .unwrap()
            .unwrap();
        let address = unsafe { object.cast::<u8>().add(slot.offset as usize).cast::<u32>() };
        let previous = unsafe { address.read_unaligned() };
        unsafe {
            address.write_unaligned(if value { previous | slot.bit_mask } else { previous & !slot.bit_mask });
        }
    }
    pub(super) unsafe fn parameter_offset(&self, function: *mut UFunction, name: &str, kind: &str) -> usize {
        let access = self.access();
        let property = unsafe {
            access.find_field(
                function.cast(),
                access.intern_str(name, FindName::Find).unwrap(),
                access.native_class(kind).unwrap(),
            )
        }
        .cast::<UProperty>();
        assert!(!property.is_null(), "parameter {name}");
        let offset = unsafe { (*property).offset };
        assert!(offset >= 0);
        offset as usize
    }
}
