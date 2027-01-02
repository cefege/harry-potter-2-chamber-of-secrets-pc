//! Frozen script-condition admission through the canonical actor-channel owner.
use std::{fs, path::PathBuf, ptr};

use hp2_abi::engine::generated::{
    AActor, ALevelInfo, FFieldNetCache, TArrayRaw, UActorChannel, UBoolProperty, UChannel, UClass, ULevel,
    UNetConnection, UNetDriver, UObject, UPackageMap, UProperty,
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult},
    name_owner::FindName,
    sha256::{self, Sha256Context},
};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

fn stage() -> PathBuf {
    let data = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"))
        .join(format!("actor-channel-profile-{}", std::process::id()));
    assert!(!root.exists(), "fixture root must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).expect("create private System");
    for entry in fs::read_dir(data.join("System")).expect("retail System") {
        let entry = entry.expect("retail entry");
        if entry.file_type().expect("retail file type").is_file() {
            fs::copy(entry.path(), root.join("System").join(entry.file_name()))
                .expect("copy private System input");
        }
    }
    for (name, expected) in [
        ("Core.u", "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
        ("Engine.u", "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
    ] {
        let bytes = fs::read(root.join("System").join(name)).expect("copied package");
        let mut context = std::mem::MaybeUninit::<Sha256Context>::uninit();
        let mut digest = [0; 32];
        // SAFETY: context and digest have the sizes required by the Core hash owner.
        unsafe {
            sha256::init(context.as_mut_ptr());
            sha256::update(
                context.as_mut_ptr(),
                bytes.as_ptr(),
                bytes.len().try_into().expect("package size"),
            );
            sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
        }
        let actual: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(actual, expected, "frozen identity {name}");
    }
    root
}

struct RowRestore {
    object: *mut UObject,
    row: i32,
}
impl Drop for RowRestore {
    fn drop(&mut self) {
        // SAFETY: the class remains live until this guard is dropped.
        unsafe {
            (*self.object)._linker_index = self.row;
        }
    }
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_channel_rejects_corrupt_condition_owner_before_cache_and_packet() {
    let root = stage();
    let owner = crate::EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .expect("default frozen Engine owner");
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_editor: false,
        is_scriptable: true,
        lazy_load: false,
    });
    // SAFETY: all objects, metadata, package-map entries and channel arrays below are
    // canonical Core-owned records, and the source mutation is restored before shutdown.
    unsafe {
        let wide: Vec<u32> = "Engine.Teleporter".chars().map(u32::from).chain([0]).collect();
        let class = access
            .static_load_class(access.native_class("Engine.Actor").unwrap(), ptr::null_mut(), &wide, 2)
            .expect("load frozen Teleporter")
            .cast::<UClass>();
        assert!(!class.is_null());
        assert_eq!((*class).class_flags & 0x800, 0, "Teleporter uses script replication");
        let property = access
            .find_field(
                class.cast(),
                access.intern_str("bChangesYaw", FindName::Find).unwrap(),
                access.native_class("Property").unwrap(),
            )
            .cast::<UProperty>();
        assert!(!property.is_null());
        assert_ne!((*property).property_flags & 0x20, 0, "frozen bChangesYaw is replicated");
        let rep_owner = (*property).rep_owner.cast::<UProperty>();
        assert!(!rep_owner.is_null(), "property linker supplies RepOwner");
        let code_owner = (*rep_owner.cast::<UObject>()).outer.cast::<UClass>();
        assert_eq!(
            (*property.cast::<UObject>()).outer,
            class.cast(),
            "bChangesYaw is declared by frozen Teleporter"
        );
        assert_eq!(code_owner, class, "this initial-update condition belongs to frozen Teleporter");
        assert!(!(*code_owner.cast::<UObject>())._linker.is_null());

        let name = |suffix: &str| {
            access
                .intern_str(&format!("ChannelProfile{}_{}", std::process::id(), suffix), FindName::Add)
                .unwrap()
        };
        let level = access
            .construct_object(
                access.native_class("Engine.Level").unwrap(),
                access.transient_package(),
                name("Level"),
                0,
                ptr::null_mut(),
            )
            .expect("construct level")
            .cast::<ULevel>();
        let info = access
            .construct_object(
                access.native_class("Engine.LevelInfo").unwrap(),
                level.cast(),
                name("Info"),
                0,
                ptr::null_mut(),
            )
            .expect("construct LevelInfo")
            .cast::<ALevelInfo>();
        let actor = access
            .construct_object(class, level.cast(), name("Actor"), 0, ptr::null_mut())
            .expect("construct retail Teleporter")
            .cast::<AActor>();
        let actors = [info.cast::<AActor>(), actor];
        let array = ptr::addr_of_mut!((*level).base.actors).cast::<TArrayRaw>();
        array_storage::set(
            Hp2ArraySlots {
                data: &raw mut (*array).data,
                num: &raw mut (*array).num,
                max: &raw mut (*array).max,
            },
            actors.len() as i32,
            size_of::<*mut AActor>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .expect("publish level actors");
        ptr::copy_nonoverlapping(actors.as_ptr(), (*array).data.cast(), actors.len());
        for member in actors {
            (*member).x_level = level.cast();
            (*member).level = info.cast();
            (*member).region.zone = info.cast();
        }
        let driver = access
            .construct_object(
                access.native_class("Engine.DemoRecDriver").unwrap(),
                access.transient_package(),
                name("Driver"),
                0,
                ptr::null_mut(),
            )
            .expect("construct canonical demo driver")
            .cast::<UNetDriver>();
        super::open_archive(driver.cast(), &root.join("channel-packets.dem"), true)
            .expect("open real private demo archive for transport shutdown");
        (*driver).notify = level.cast::<u8>().add(size_of::<UObject>()).cast();
        let url = ptr::addr_of!((*level).base.url);
        let connection = access
            .construct_object_with_constructor(
                access.native_class("Engine.DemoRecConnection").unwrap(),
                access.transient_package(),
                name("Connection"),
                0,
                ptr::null_mut(),
                |access, object| {
                    crate::connection_owner::construct_parameterized(access, object.cast(), driver, url)?;
                    (*object.cast::<UNetConnection>()).max_packet = 512;
                    (*object.cast::<UNetConnection>()).state = crate::net_demo::USOCK_OPEN;
                    Ok(())
                },
            )
            .expect("construct canonical connection and package map")
            .cast::<UNetConnection>();
        let clients = ptr::addr_of_mut!((*driver).client_connections);
        let client_index = array_storage::add(
            Hp2ArraySlots {
                data: &raw mut (*clients).data,
                num: &raw mut (*clients).num,
                max: &raw mut (*clients).max,
            },
            1,
            size_of::<*mut UNetConnection>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .expect("register canonical client connection");
        (*clients).data.cast::<*mut UNetConnection>().add(client_index as usize).write_unaligned(connection);
        crate::connection_owner::init_out(access, connection).expect("initialize packet writer");
        let map = (*connection).package_map.cast::<UPackageMap>();
        access
            .package_map_add_linker(map, (*class.cast::<UObject>())._linker.cast())
            .expect("add frozen Engine linker");
        access.package_map_compute(map).expect("compute genuine package map");
        let cache = access.package_map_get_class_net_cache(map, class).expect("build class net cache");
        assert!(!cache.is_null(), "Teleporter is mapped");
        let entries = (*cache).rep_properties;
        let mut condition = None;
        for index in 0..entries.num {
            let entry = entries.data.cast::<*mut FFieldNetCache>().add(index as usize).read_unaligned();
            if (*entry).field == property.cast() {
                condition = Some((*entry).condition_index);
            }
        }
        let condition = condition.expect("genuine package-map cache admits Teleporter.bChangesYaw") as usize;
        let channel =
            crate::connection_owner::create_channel(access, connection, crate::level_net::CHTYPE_ACTOR, 1, 1)
                .expect("create published actor channel")
                .cast::<UActorChannel>();
        assert!(!channel.is_null());
        crate::actor_channel_owner::set_actor(access, channel, actor)
            .expect("attach real actor and allocate condition cache");
        let base = channel.cast::<UChannel>();
        (*base).open_packet_id = 0; // Exercise subsequent updates, without initial actor serialization.
        assert!(condition < (*channel).rep_eval.num as usize);
        let eval = (*channel).rep_eval.data.cast::<u8>().add(condition);
        let mask = (*property.cast::<UBoolProperty>()).bit_mask;
        let current = actor.cast::<u8>().add((*property).offset as usize).cast::<u32>();
        let recent = (*channel).recent.data.cast::<u8>().add((*property).offset as usize).cast::<u32>();
        let current_bits = current.read_unaligned();
        recent.write_unaligned((recent.read_unaligned() & !mask) | ((current_bits ^ mask) & mask));
        (*actor).role = 1;
        let before_bits = (*connection).out.num;
        let before_reps = (*level).num_reps;
        let object = code_owner.cast::<UObject>();
        let guard = RowRestore { object, row: (*object)._linker_index };
        (*object)._linker_index = guard.row.checked_add(1).expect("export row fits");
        let error = crate::actor_channel_owner::replicate_actor(access, channel)
            .expect_err("corrupt frozen condition owner must be rejected");
        assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{error}");
        assert_eq!(*eval, 0, "rejection precedes condition-cache publication");
        assert_eq!((*connection).out.num, before_bits, "rejection precedes packet writer effects");
        assert_eq!((*level).num_reps, before_reps, "rejection precedes property serialization");
        drop(guard);
        crate::actor_channel_owner::replicate_actor(access, channel).expect("restored non-initial condition");
        assert_eq!(*eval, 2, "subsequent-update condition is cached false");
        assert_ne!(
            recent.read_unaligned() & mask,
            current.read_unaligned() & mask,
            "false condition leaves this property unsent; other native fields have independent replication"
        );
        (*actor).role = 4;
        (*base).open_packet_id = crate::prim::INDEX_NONE; // Real initial update sets bNetInitial.
        crate::actor_channel_owner::replicate_actor(access, channel)
            .expect("restored initial authority condition and property send");
        assert_eq!(*eval, 3, "initial authority condition is cached true");
        assert_eq!(
            recent.read_unaligned() & mask,
            current.read_unaligned() & mask,
            "sent property updates Recent"
        );
        assert!((*level).num_reps > before_reps, "property serialization updates level count");
        assert!((*connection).out.num > before_bits, "packet bits are queued locally");
    }
    owner.shutdown().expect("ordered owner shutdown");
}
