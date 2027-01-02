//! Frozen condition ownership through the actual Actor RPC routing owner.
use super::*;
use hp2_abi::engine::generated::{TArrayRaw, UStruct};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    name_owner::FindName,
};

struct RestoreRow {
    object: *mut UObject,
    row: i32,
}
impl Drop for RestoreRow {
    fn drop(&mut self) {
        // SAFETY: the guard drops before the owning EngineOwner and metadata.
        unsafe {
            (*self.object)._linker_index = self.row;
        }
    }
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_rpc_condition_source_rejection_preserves_routing_state() {
    let owner = crate::render_owner::render_test_support::owner("rpc-condition-source");
    let access = owner.access();
    // SAFETY: all records are canonical native allocations retained by owner.
    // The real condition is false before any connection/packet access, so null
    // parameter and stack pointers are never read by serialization or execution.
    unsafe {
        let class = access.native_class("Engine.Actor").expect("frozen Actor class");
        let function = access
            .find_field(
                class.cast(),
                access.intern_str("DemoPlaySound", FindName::Find).unwrap(),
                access.native_class("Core.Function").unwrap(),
            )
            .cast::<UFunction>();
        assert!(!function.is_null(), "genuine Actor RPC declaration");
        assert_ne!((*function).function_flags & FUNC_NET, 0);
        assert_ne!((*function).function_flags & FUNC_SIMULATED, 0);
        assert_eq!((*function).function_flags & FUNC_STATIC, 0);
        assert!((*function.cast::<UField>()).super_field.is_null(), "declaring RPC owns condition");
        let script = (*class.cast::<UStruct>()).script;
        let offset = i32::from((*function).rep_offset);
        assert!(!script.data.is_null() && offset >= 0 && offset < script.num);
        let source = class.cast::<UObject>();
        assert!(!(*source)._linker.is_null(), "attached frozen class condition");

        let level =
            crate::render_owner::render_test_support::construct(access, "Engine.Level").cast::<ULevel>();
        let info = access
            .construct_object(
                access.native_class("Engine.LevelInfo").unwrap(),
                level.cast(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<ALevelInfo>();
        let actor = info.cast::<AActor>();
        let actors = ptr::addr_of_mut!((*level).base.actors).cast::<TArrayRaw>();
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
        (*actor).x_level = level.cast();
        (*actor).level = info.cast();
        (*actor).region.zone = info.cast();
        (*actor).role = ROLE_SIMULATED_PROXY;
        (*actor).remote_role = ROLE_AUTHORITY;
        (*info).net_mode = 3;
        assert!((*level).base.demo_rec_driver.is_null());
        assert!((*level).base.net_driver.is_null());
        assert_eq!(
            access.eval_rep_condition(actor.cast(), class, offset, ptr::null_mut()).unwrap(),
            0,
            "real non-authority RPC condition rejects transport"
        );
        assert!(
            !process_remote(access, actor, function, ptr::null_mut()).unwrap(),
            "real RPC route reaches false condition without requiring a connection"
        );

        let restore = RestoreRow { object: source, row: (*source)._linker_index };
        (*source)._linker_index = restore.row.checked_add(1).unwrap();
        let rejected = process_remote(access, actor, function, ptr::null_mut());
        drop(restore);
        let error = rejected.expect_err("actual RPC route must authenticate its condition owner");
        assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{error}");
        assert_eq!(((*actor).role, (*actor).remote_role), (ROLE_SIMULATED_PROXY, ROLE_AUTHORITY));
        assert_eq!((*info).net_mode, 3);
        assert!((*level).base.demo_rec_driver.is_null());
        assert!((*level).base.net_driver.is_null());
        assert!(
            !process_remote(access, actor, function, ptr::null_mut()).unwrap(),
            "restored source preserves the actual false-condition routing outcome"
        );
    }
    owner.shutdown().expect("ordered owner shutdown");
}
