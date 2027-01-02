//! `UActorChannel` entry points and the generic `SetActor`, `ReceivedBunch` and
//! `ReplicateActor` policies over their leaf traits.

use super::*;

///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn actor_init(
    s: &Hp2NetChanServices,
    ch: *mut UActorChannel,
    conn: *mut UNetConnection,
    index: i32,
    local: i32,
) -> Result<(), Thrown> {
    unsafe {
        channel_init(ch.cast(), conn, index, local);
        call!((s.chan_driver_notify_get_level)((*conn).driver, &mut (*ch).level));
        call!((s.chan_driver_time_into)((*conn).driver, (*ch).relevant_time.as_mut_ptr()));
        call!((s.chan_driver_time_minus_spawn_priority)((*conn).driver, (*ch).last_update_time.as_mut_ptr()));
        (*ch).num_reps = 0;
        Ok(())
    }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn actor_set_closing(s: &Hp2NetChanServices, ch: *mut UActorChannel) -> Result<(), Thrown> {
    unsafe {
        if !(*ch).actor.is_null() {
            let c = (*ch.cast::<UChannel>()).connection;
            call!((s.chan_conn_actor_channels_remove)(c, (*ch).actor));
        }
        channel_set_closing_flag(ch.cast());
        Ok(())
    }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn actor_close(s: &Hp2NetChanServices, ch: *mut UActorChannel) -> Result<(), Thrown> {
    unsafe {
        channel_close(s, ch.cast())?;
        (*ch).actor = std::ptr::null_mut();
    }
    Ok(())
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn actor_tick(s: &Hp2NetChanServices, ch: *mut UActorChannel) -> Result<(), Thrown> {
    unsafe { channel_tick(s, ch.cast()) }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn actor_destroy(s: &Hp2NetChanServices, ch: *mut UActorChannel) -> Result<(), Thrown> {
    unsafe {
        let base = ch.cast::<UChannel>();
        let conn = (*base).connection;
        if conn.is_null() {
            checked!(s, "Connection", 588);
        }
        if channel_route_destroy(s, base)? != 0 {
            return Ok(());
        }
        let slots = std::ptr::addr_of!((*conn.cast::<UNetConnection>()).channels).cast::<*mut c_void>();
        if *slots.offset((*base).ch_index as isize) != ch.cast() {
            checked!(s, "Connection->Channels[ChIndex]==this", 591);
        }
        actor_set_closing(s, ch)?;

        let driver = (*conn.cast::<UNetConnection>()).driver;
        let server = (*driver.cast::<UNetDriver>()).server_connection;
        if (*ch).recent.num != 0 {
            if (*ch).actor_class.is_null() {
                checked!(s, "ActorClass", 599);
            }
            call!((s.chan_property_exit_recent)((*ch).recent.data.cast(), (*ch).actor_class,));
        }

        if !server.is_null() {
            if !(*ch).actor.is_null() {
                let mut valid = 0;
                call!((s.chan_object_is_valid)((*ch).actor, &mut valid));
                if valid == 0 {
                    checked!(s, "Actor->IsValid()", 612);
                }
            }
            if (*ch).level.is_null() {
                checked!(s, "Level", 613);
            }
            let mut valid = 0;
            call!((s.chan_object_is_valid)((*ch).level, &mut valid));
            if valid == 0 {
                checked!(s, "Level->IsValid()", 614);
            }
            if conn.is_null() {
                checked!(s, "Connection", 615);
            }
            call!((s.chan_object_is_valid)(conn, &mut valid));
            if valid == 0 {
                checked!(s, "Connection->IsValid()", 616);
            }
            if driver.is_null() {
                checked!(s, "Connection->Driver", 617);
            }
            call!((s.chan_object_is_valid)(driver, &mut valid));
            if valid == 0 {
                checked!(s, "Connection->Driver->IsValid()", 618);
            }
            if !(*ch).actor.is_null() {
                let mut temporary = 0;
                let mut is_static = 0;
                let mut no_delete = 0;
                call!((s.chan_actor_flags)(
                    (*ch).actor,
                    &mut valid,
                    &mut temporary,
                    &mut is_static,
                    &mut no_delete,
                ));
                if temporary == 0 {
                    let mut actor_level = std::ptr::null_mut();
                    call!((s.chan_actor_level)((*ch).actor, &mut actor_level));
                    call!((s.chan_level_destroy_actor)(actor_level, (*ch).actor, 1));
                }
            }
        } else if !(*ch).actor.is_null() && (*base).open_acked == 0 {
            call!((s.chan_conn_remove_sent_temporary)(conn, (*ch).actor));
        }
        channel_destroy(s, base)?;
        Ok(())
    }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn actor_received_nak(
    s: &Hp2NetChanServices,
    ch: *mut UActorChannel,
    id: i32,
) -> Result<(), Thrown> {
    unsafe {
        channel_received_nak(s, ch.cast(), id)?;
        if !(*ch).actor_class.is_null() {
            let mut count = 0;
            call!((s.chan_array_num)(std::ptr::addr_of!((*ch).retirement), &mut count));
            for i in (0..count).rev() {
                let mut retirement = std::ptr::null_mut();
                call!((s.chan_retirement_get)(
                    std::ptr::addr_of_mut!((*ch).retirement).cast(),
                    i,
                    &mut retirement,
                ));
                let mut packet = 0;
                let mut reliable = 0;
                call!((s.chan_retirement_out_packet)(retirement, &mut packet));
                call!((s.chan_retirement_reliable)(retirement, &mut reliable));
                if packet == id && reliable == 0 {
                    let mut inserted = 0;
                    call!((s.chan_array_add_unique_i32)(
                        std::ptr::addr_of_mut!((*ch).dirty),
                        i,
                        &mut inserted,
                    ));
                }
            }
        }
        Ok(())
    }
}

///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
/// Property metadata used by the shared ActorChannel receive policies.
#[derive(Clone, Copy)]
pub(crate) struct ActorPropertyMetadata {
    pub offset: i32,
    pub element_size: i32,
    pub array_dim: i32,
    pub index: i32,
    pub flags: i32,
}

/// Operations shared by native and canonical actor-channel receive policy.
pub(crate) trait ActorSetActorOps {
    type Error;
    unsafe fn check_fail(
        &mut self,
        expression: &'static std::ffi::CStr,
        line: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn actor_class(&mut self, actor: *mut c_void) -> Result<*mut UClass, Self::Error>;
    unsafe fn class_net_cache(
        &mut self,
        package_map: *mut UPackageMap,
        class: *mut UClass,
    ) -> Result<*mut FClassNetCache, Self::Error>;
    unsafe fn actor_channel_set(
        &mut self,
        connection: *mut UNetConnection,
        actor: *mut c_void,
        channel: *mut UActorChannel,
    ) -> Result<(), Self::Error>;
    unsafe fn rep_eval_add_zeroed(
        &mut self,
        channel: *mut UActorChannel,
        count: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn actor_flags(&mut self, actor: *mut c_void) -> Result<(i32, i32, i32, i32), Self::Error>;
    unsafe fn recent_add(&mut self, channel: *mut UActorChannel, size: i32) -> Result<*mut u8, Self::Error>;
    unsafe fn object_init_properties(
        &mut self,
        data: *mut u8,
        size: i32,
        class: *mut UClass,
    ) -> Result<(), Self::Error>;
    unsafe fn property_metadata(
        &mut self,
        property: *mut UProperty,
    ) -> Result<ActorPropertyMetadata, Self::Error>;
    unsafe fn property_bool_mask(&mut self, property: *mut UProperty) -> Result<u32, Self::Error>;
    unsafe fn property_is_bool(&mut self, property: *mut UProperty) -> Result<bool, Self::Error>;
    unsafe fn property_destroy_value(
        &mut self,
        property: *mut UProperty,
        data: *mut c_void,
    ) -> Result<(), Self::Error>;
    unsafe fn mem_zero(&mut self, data: *mut u8, size: i32) -> Result<(), Self::Error>;
    unsafe fn retirement_empty(&mut self, channel: *mut UActorChannel, count: i32)
    -> Result<(), Self::Error>;
    unsafe fn retirement_num(&mut self, channel: *mut UActorChannel) -> Result<i32, Self::Error>;
    unsafe fn retirement_add(&mut self, channel: *mut UActorChannel) -> Result<(), Self::Error>;
}

/// Engine-specific leaves needed by the common `UActorChannel::ReceivedBunch`
/// body. CoreAccess is held by its Core implementation, never passed to native.
pub(crate) trait ActorReceiveOps: ActorSetActorOps {
    unsafe fn invalid_new_channel_packet(&mut self, bunch: *mut FInBunch) -> Result<(), Self::Error>;
    unsafe fn serialize_object(&mut self, bunch: *mut FInBunch) -> Result<*mut c_void, Self::Error>;
    unsafe fn object_is_actor(&mut self, object: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn object_is_class(&mut self, object: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn class_is_actor_subclass(&mut self, class: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn log_invalid_actor_class(&mut self) -> Result<(), Self::Error>;
    unsafe fn serialize_vector(&mut self, bunch: *mut FInBunch) -> Result<FVector, Self::Error>;
    unsafe fn spawn_actor(
        &mut self,
        level: *mut c_void,
        class: *mut c_void,
        location: FVector,
    ) -> Result<*mut c_void, Self::Error>;
    unsafe fn log_actor_not_spawned(&mut self) -> Result<(), Self::Error>;
    unsafe fn actor_pre_net_receive(&mut self, actor: *mut c_void) -> Result<(), Self::Error>;
    unsafe fn actor_post_net_receive(&mut self, actor: *mut c_void) -> Result<(), Self::Error>;
    unsafe fn actor_post_net_begin_play(&mut self, actor: *mut c_void) -> Result<(), Self::Error>;
    unsafe fn actor_is_player_pawn(&mut self, actor: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn actor_player(&mut self, actor: *mut c_void) -> Result<*mut c_void, Self::Error>;
    unsafe fn player_is_viewport(&mut self, player: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn cache_max_index(&mut self, cache: *mut FClassNetCache) -> Result<i32, Self::Error>;
    unsafe fn bunch_read_int(&mut self, bunch: *mut FInBunch, max_index: i32) -> Result<i32, Self::Error>;
    unsafe fn bunch_is_error(&mut self, bunch: *mut FInBunch) -> Result<bool, Self::Error>;
    unsafe fn cache_from_index(
        &mut self,
        cache: *mut FClassNetCache,
        index: i32,
    ) -> Result<*mut FFieldNetCache, Self::Error>;
    unsafe fn field_kind(&mut self, field: *mut c_void) -> Result<i32, Self::Error>;
    unsafe fn property_owner_class(&mut self, property: *mut UProperty) -> Result<*mut UClass, Self::Error>;
    unsafe fn actor_roles(&mut self, actor: *mut c_void) -> Result<(u8, u8), Self::Error>;
    unsafe fn frame_step_condition(
        &mut self,
        actor: *mut c_void,
        owner_class: *mut UClass,
        rep_offset: i32,
    ) -> Result<u32, Self::Error>;
    unsafe fn retirement_get(
        &mut self,
        channel: *mut UActorChannel,
        index: i32,
    ) -> Result<*mut c_void, Self::Error>;
    unsafe fn retirement_in_packet(&mut self, retirement: *mut c_void) -> Result<i32, Self::Error>;
    unsafe fn retirement_set_in_packet(
        &mut self,
        retirement: *mut c_void,
        packet: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn with_network_mem_scope<T>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<T, Self::Error>,
    ) -> Result<T, Self::Error>;
    unsafe fn mem_new_zeroed(&mut self, size: i32) -> Result<*mut u8, Self::Error>;
    unsafe fn property_net_serialize(
        &mut self,
        property: *mut UProperty,
        bunch: *mut FInBunch,
        package_map: *mut UPackageMap,
        data: *mut u8,
    ) -> Result<(), Self::Error>;
    unsafe fn property_copy_single(
        &mut self,
        property: *mut UProperty,
        destination: *mut u8,
        source: *mut u8,
    ) -> Result<(), Self::Error>;
    unsafe fn bunch_serialize_byte(&mut self, bunch: *mut FInBunch) -> Result<u8, Self::Error>;
    unsafe fn field_name(&mut self, field: *mut c_void) -> Result<i32, Self::Error>;
    unsafe fn function_find(&mut self, actor: *mut c_void, name: i32) -> Result<*mut UFunction, Self::Error>;
    unsafe fn function_super(&mut self, function: *mut UFunction) -> Result<*mut UFunction, Self::Error>;
    unsafe fn function_metadata(
        &mut self,
        function: *mut UFunction,
    ) -> Result<(*mut UClass, i32), Self::Error>;
    unsafe fn log_received_unwanted_function(
        &mut self,
        name: i32,
        actor: *mut c_void,
    ) -> Result<(), Self::Error>;
    unsafe fn function_param_first(
        &mut self,
        function: *mut UFunction,
    ) -> Result<*mut UProperty, Self::Error>;
    unsafe fn function_param_next(
        &mut self,
        parameter: *mut UProperty,
    ) -> Result<*mut UProperty, Self::Error>;
    unsafe fn object_to_index(
        &mut self,
        package_map: *mut UPackageMap,
        object: *mut c_void,
    ) -> Result<i32, Self::Error>;
    unsafe fn bunch_read_bit(&mut self, bunch: *mut FInBunch) -> Result<bool, Self::Error>;
    unsafe fn actor_set_client_demo_net_func(
        &mut self,
        actor: *mut c_void,
        value: bool,
    ) -> Result<(), Self::Error>;
    unsafe fn actor_process_event(
        &mut self,
        actor: *mut c_void,
        function: *mut UFunction,
        parameters: *mut u8,
    ) -> Result<(), Self::Error>;
    unsafe fn actor_handle_client_player(
        &mut self,
        connection: *mut UNetConnection,
        actor: *mut c_void,
    ) -> Result<(), Self::Error>;
}

/// Operations shared by native and canonical actor-channel send policy.
pub(crate) trait ActorReplicateOps: ActorSetActorOps {
    unsafe fn with_out_bunch<T>(
        &mut self,
        channel: *mut UChannel,
        close: i32,
        body: impl FnOnce(&mut Self, *mut FOutBunch) -> Result<T, Self::Error>,
    ) -> Result<T, Self::Error>;
    unsafe fn with_mem_scope<T>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<T, Self::Error>,
    ) -> Result<T, Self::Error>;
    unsafe fn out_bunch_is_error(&mut self, bunch: *mut FOutBunch) -> Result<bool, Self::Error>;
    unsafe fn array_num(&mut self, array: *const TArrayRaw) -> Result<i32, Self::Error>;
    unsafe fn retirement_get(
        &mut self,
        channel: *mut UActorChannel,
        index: i32,
    ) -> Result<*mut c_void, Self::Error>;
    unsafe fn retirement_out_packet(&mut self, retirement: *mut c_void) -> Result<i32, Self::Error>;
    unsafe fn retirement_reliable(&mut self, retirement: *mut c_void) -> Result<i32, Self::Error>;
    unsafe fn array_add_unique_i32(&mut self, array: *mut TArrayRaw, value: i32) -> Result<(), Self::Error>;
    unsafe fn actor_is_player_pawn(&mut self, actor: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn actor_player(&mut self, actor: *mut c_void) -> Result<*mut c_void, Self::Error>;
    unsafe fn player_is_viewport(&mut self, player: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn driver_recording_demo(&mut self, driver: *mut UNetDriver) -> Result<bool, Self::Error>;
    unsafe fn actor_net_mode_client(&mut self, actor: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn pm_serialize_object(
        &mut self,
        map: *mut UPackageMap,
        bunch: *mut FOutBunch,
        object: *mut *mut c_void,
    ) -> Result<bool, Self::Error>;
    unsafe fn out_bunch_serialize_vector(
        &mut self,
        bunch: *mut FOutBunch,
        vector: *mut FVector,
    ) -> Result<(), Self::Error>;
    unsafe fn actor_roles(&mut self, actor: *mut c_void) -> Result<(u8, u8), Self::Error>;
    unsafe fn mem_new_int(&mut self, count: i32) -> Result<*mut i32, Self::Error>;
    unsafe fn actor_optimized_rep_list(
        &mut self,
        actor: *mut c_void,
        compare: *mut u8,
        retirement: *mut c_void,
        reps: *mut i32,
        map: *mut UPackageMap,
        num_reps: i32,
    ) -> Result<(*mut i32, i32), Self::Error>;
    unsafe fn actor_should_script_replicate(&mut self, actor: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn cache_rep_property_at(
        &mut self,
        cache: *mut FClassNetCache,
        index: i32,
    ) -> Result<*mut FFieldNetCache, Self::Error>;
    unsafe fn property_is_object(&mut self, property: *mut UProperty) -> Result<bool, Self::Error>;
    unsafe fn can_serialize_object(
        &mut self,
        map: *mut UPackageMap,
        object_value: *mut c_void,
    ) -> Result<bool, Self::Error>;
    unsafe fn property_identical(
        &mut self,
        property: *mut UProperty,
        a: *mut u8,
        b: *mut u8,
    ) -> Result<bool, Self::Error>;
    unsafe fn property_replicated_metadata(
        &mut self,
        property: *mut UProperty,
    ) -> Result<(*mut c_void, i32), Self::Error>;
    unsafe fn property_owner_class(&mut self, property: *mut UProperty) -> Result<*mut UClass, Self::Error>;
    unsafe fn frame_step_condition(
        &mut self,
        actor: *mut c_void,
        owner_class: *mut UClass,
        offset: i32,
    ) -> Result<u32, Self::Error>;
    unsafe fn class_rep_record(&mut self, class: *mut UClass, index: i32)
    -> Result<*mut c_void, Self::Error>;
    unsafe fn rep_record_metadata(
        &mut self,
        record: *mut c_void,
    ) -> Result<(*mut UProperty, i32), Self::Error>;
    unsafe fn property_name_kind(&mut self, property: *mut UProperty) -> Result<i32, Self::Error>;
    unsafe fn cache_from_field(
        &mut self,
        cache: *mut FClassNetCache,
        field: *mut c_void,
    ) -> Result<*mut FFieldNetCache, Self::Error>;
    unsafe fn cache_max_index(&mut self, cache: *mut FClassNetCache) -> Result<i32, Self::Error>;
    unsafe fn bunch_write_int(
        &mut self,
        bunch: *mut FOutBunch,
        value: i32,
        max_index: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn bunch_write_byte(&mut self, bunch: *mut FOutBunch, value: u8) -> Result<(), Self::Error>;
    unsafe fn property_net_serialize(
        &mut self,
        property: *mut UProperty,
        bunch: *mut FOutBunch,
        package_map: *mut UPackageMap,
        data: *mut u8,
    ) -> Result<bool, Self::Error>;
    unsafe fn property_copy_single(
        &mut self,
        property: *mut UProperty,
        destination: *mut u8,
        source: *mut u8,
    ) -> Result<(), Self::Error>;
    unsafe fn actor_level_num_reps_add(&mut self, actor: *mut c_void) -> Result<(), Self::Error>;
    unsafe fn bunch_mark_pop(
        &mut self,
        bunch: *mut FOutBunch,
        overflowed: i32,
        num: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn mark_num_bits(&mut self, bunch: *mut FOutBunch) -> Result<i32, Self::Error>;
    unsafe fn send_bunch(
        &mut self,
        channel: *mut UChannel,
        bunch: *mut FOutBunch,
        merge: i32,
    ) -> Result<i32, Self::Error>;
    unsafe fn array_remove_item_i32(&mut self, array: *mut TArrayRaw, index: i32) -> Result<(), Self::Error>;
    unsafe fn retirement_set_out(
        &mut self,
        channel: *mut UActorChannel,
        index: i32,
        packet: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn retirement_set_reliable(
        &mut self,
        retirement: *mut c_void,
        reliable: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn conn_add_sent_temporary(
        &mut self,
        connection: *mut UNetConnection,
        actor: *mut c_void,
    ) -> Result<(), Self::Error>;
    unsafe fn driver_time_into(
        &mut self,
        driver: *mut UNetDriver,
        destination: *mut u8,
    ) -> Result<(), Self::Error>;
}

/// Applies the actor-channel assignment algorithm through a native or Core operation adapter.
///
/// # Safety
/// `channel`, `actor`, and all backing engine records must remain live for this call.
pub(crate) unsafe fn set_actor_with<O: ActorSetActorOps>(
    channel: *mut UActorChannel,
    actor: *mut c_void,
    ops: &mut O,
) -> Result<(), O::Error> {
    unsafe {
        let base = channel.cast::<UChannel>();
        if (*base).closing != 0 {
            let expression = c"!Closing";
            ops.check_fail(expression, 648)?;
        }
        if !(*channel).actor.is_null() {
            let expression = c"Actor==NULL";
            ops.check_fail(expression, 649)?;
        }
        (*channel).actor = actor;
        (*channel).actor_class = ops.actor_class(actor)?.cast();
        let connection = (*base).connection.cast::<UNetConnection>();
        let package_map = (*connection).package_map.cast::<UPackageMap>();
        let cache = ops.class_net_cache(package_map, (*channel).actor_class.cast())?;
        ops.actor_channel_set(connection, actor, channel)?;
        ops.rep_eval_add_zeroed(channel, (*cache).rep_condition_count)?;
        let (_, temporary, _, _) = ops.actor_flags(actor)?;
        if temporary == 0 {
            let size = (*(*channel).actor_class.cast::<UClass>()).defaults.num;
            let recent = ops.recent_add(channel, size)?;
            ops.object_init_properties(recent, size, (*channel).actor_class.cast())?;
            let mut property = (*(*channel).actor_class.cast::<UStruct>()).config_link;
            while !property.is_null() {
                let metadata = ops.property_metadata(property.cast())?;
                let dest = recent.add(metadata.offset as usize);
                if metadata.flags & 0x0000_0008 != 0 {
                    ops.property_destroy_value(property.cast(), dest.cast())?;
                }
                if ops.property_is_bool(property.cast())? {
                    let mask = ops.property_bool_mask(property.cast())?;
                    *dest.cast::<u32>() &= !mask;
                } else {
                    ops.mem_zero(dest, metadata.element_size.wrapping_mul(metadata.array_dim))?;
                }
                property = (*property.cast::<UProperty>()).config_link_next;
            }
        }
        let reps = (*(*channel).actor_class.cast::<UClass>()).class_reps.num;
        ops.retirement_empty(channel, reps)?;
        let mut retirement_count = ops.retirement_num(channel)?;
        while retirement_count < reps {
            ops.retirement_add(channel)?;
            retirement_count += 1;
        }
        Ok(())
    }
}

/// Decodes and applies an actor-channel bunch through the supplied backend operations.
///
/// # Safety
/// `channel` and `bunch` plus all referenced engine objects must remain valid during processing.
pub(crate) unsafe fn actor_received_bunch_with<O: ActorReceiveOps>(
    channel: *mut UActorChannel,
    bunch: *mut FInBunch,
    ops: &mut O,
) -> Result<(), O::Error> {
    unsafe {
        let base = channel.cast::<UChannel>();
        if (*base).closing != 0 {
            let expression = c"!Closing";
            ops.check_fail(expression, 704)?;
        }
        if (*base).broken != 0 {
            return Ok(());
        }
        let mut just_spawned = false;
        if (*channel).actor.is_null() {
            if (*bunch).b_open == 0 {
                ops.invalid_new_channel_packet(bunch)?;
                (*base).broken = 1;
                return Ok(());
            }
            let object = ops.serialize_object(bunch)?;
            let mut actor = object;
            if !ops.object_is_actor(object)? {
                if !ops.object_is_class(object)? || !ops.class_is_actor_subclass(object)? {
                    ops.log_invalid_actor_class()?;
                    (*base).broken = 1;
                    return Ok(());
                }
                let location = ops.serialize_vector(bunch)?;
                actor = ops.spawn_actor((*channel).level.cast(), object, location)?;
                just_spawned = true;
                if actor.is_null() {
                    ops.log_actor_not_spawned()?;
                    (*base).broken = 1;
                    return Ok(());
                }
            }
            set_actor_with(channel, actor, ops)?;
        }
        let connection = (*base).connection.cast::<UNetConnection>();
        let driver = (*connection).driver.cast::<UNetDriver>();
        let class_cache =
            ops.class_net_cache((*connection).package_map.cast(), (*channel).actor_class.cast())?;
        (*(*channel).actor.cast::<AActor>()).set_b_net_owner(false);
        let mut top = (*channel).actor;
        while !(*top.cast::<AActor>()).owner.is_null() {
            top = (*top.cast::<AActor>()).owner;
        }
        let player = if ops.actor_is_player_pawn(top)? { ops.actor_player(top)? } else { ptr::null_mut() };
        let server_connection = (*driver).server_connection;
        if !server_connection.is_null() {
            if !player.is_null() && ops.player_is_viewport(player)? {
                (*(*channel).actor.cast::<AActor>()).set_b_net_owner(true);
            }
        } else if player == connection.cast() {
            (*(*channel).actor.cast::<AActor>()).set_b_net_owner(true);
        }
        let max_index = ops.cache_max_index(class_cache)?;
        let mut rep_index = ops.bunch_read_int(bunch, max_index)?;
        let mut bunch_error = ops.bunch_is_error(bunch)?;
        let mut field_cache =
            if bunch_error { ptr::null_mut() } else { ops.cache_from_index(class_cache, rep_index)? };
        while !field_cache.is_null() {
            ops.actor_pre_net_receive((*channel).actor)?;
            let mut field = (*field_cache).field;
            let mut kind = ops.field_kind(field)?;
            while !field_cache.is_null() && kind == 1 {
                let property = field.cast::<UProperty>();
                let metadata = ops.property_metadata(property)?;
                let element = if metadata.array_dim != 1 { ops.bunch_serialize_byte(bunch)? } else { 0 };
                let mut dest_actor = (*channel).actor.cast::<u8>();
                let mut dest_recent = if (*channel).recent.num != 0 {
                    (*channel).recent.data.cast::<u8>()
                } else {
                    ptr::null_mut()
                };
                if server_connection.is_null() {
                    let (role, remote_role) = ops.actor_roles((*channel).actor)?;
                    (*(*channel).actor.cast::<AActor>()).role = remote_role;
                    (*(*channel).actor.cast::<AActor>()).remote_role = role;
                    // The swapped roles are restored before a predicate error propagates.
                    let evaluated = match ops.property_owner_class(property) {
                        Ok(owner_class) => ops.frame_step_condition(
                            (*channel).actor,
                            owner_class,
                            (*property).rep_offset as i32,
                        ),
                        Err(error) => Err(error),
                    };
                    (*(*channel).actor.cast::<AActor>()).role = role;
                    (*(*channel).actor.cast::<AActor>()).remote_role = remote_role;
                    let value = evaluated?;
                    if value == 0 || !(*(*channel).actor.cast::<AActor>()).b_net_owner() {
                        dest_actor = ptr::null_mut();
                        dest_recent = ptr::null_mut();
                    }
                }
                let retirement_index = metadata.index + i32::from(element);
                let retirement = ops.retirement_get(channel, retirement_index)?;
                let in_packet = ops.retirement_in_packet(retirement)?;
                if (*bunch).packet_id >= in_packet {
                    ops.retirement_set_in_packet(retirement, (*bunch).packet_id)?;
                } else {
                    dest_actor = ptr::null_mut();
                    dest_recent = ptr::null_mut();
                }
                ops.with_network_mem_scope(|ops| {
                    let data = if dest_actor.is_null() {
                        ops.mem_new_zeroed(metadata.element_size)?
                    } else {
                        dest_actor
                            .add(metadata.offset as usize + element as usize * metadata.element_size as usize)
                    };
                    ops.property_net_serialize(property, bunch, (*connection).package_map.cast(), data)?;
                    if !dest_recent.is_null() {
                        ops.property_copy_single(
                            property,
                            dest_recent.add(
                                metadata.offset as usize + element as usize * metadata.element_size as usize,
                            ),
                            data,
                        )?;
                    }
                    Ok(())
                })?;
                rep_index = ops.bunch_read_int(bunch, max_index)?;
                bunch_error = ops.bunch_is_error(bunch)?;
                field_cache =
                    if bunch_error { ptr::null_mut() } else { ops.cache_from_index(class_cache, rep_index)? };
                if !field_cache.is_null() {
                    field = (*field_cache).field;
                    kind = ops.field_kind(field)?;
                }
            }
            ops.actor_post_net_receive((*channel).actor)?;
            if just_spawned {
                ops.actor_post_net_begin_play((*channel).actor)?;
                just_spawned = false;
            }
            if !field_cache.is_null() && kind == 2 {
                let name = ops.field_name(field)?;
                let function = ops.function_find((*channel).actor, name)?;
                if function.is_null() {
                    let expression = c"Function";
                    ops.check_fail(expression, 856)?;
                    return Ok(());
                }
                let mut root = function;
                loop {
                    let parent = ops.function_super(root)?;
                    if parent.is_null() {
                        break;
                    }
                    root = parent;
                }
                let mut ignore = false;
                if server_connection.is_null() {
                    let (role, remote_role) = ops.actor_roles((*channel).actor)?;
                    (*(*channel).actor.cast::<AActor>()).role = remote_role;
                    (*(*channel).actor.cast::<AActor>()).remote_role = role;
                    // The swapped roles are restored before a predicate error propagates.
                    let evaluated = match ops.function_metadata(root) {
                        Ok((owner_class, _)) => {
                            ops.frame_step_condition((*channel).actor, owner_class, (*root).rep_offset as i32)
                        }
                        Err(error) => Err(error),
                    };
                    (*(*channel).actor.cast::<AActor>()).role = role;
                    (*(*channel).actor.cast::<AActor>()).remote_role = remote_role;
                    let condition = evaluated?;
                    if condition == 0 || !(*(*channel).actor.cast::<AActor>()).b_net_owner() {
                        ignore = true;
                        ops.log_received_unwanted_function(name, (*channel).actor)?;
                    }
                }
                ops.with_network_mem_scope(|ops| {
                    let (_, params_size) = ops.function_metadata(function)?;
                    let params = ops.mem_new_zeroed(params_size)?;
                    let mut parameter = ops.function_param_first(function)?;
                    while !parameter.is_null() {
                        let flags = (*parameter).property_flags;
                        if flags
                            & (hp2_core::class_metadata::METADATA_CPF_PARM
                                | hp2_core::class_metadata::METADATA_CPF_RETURN)
                            == hp2_core::class_metadata::METADATA_CPF_PARM
                            && ops.object_to_index((*connection).package_map.cast(), parameter.cast())?
                                != crate::prim::INDEX_NONE
                        {
                            let present = if ops.property_is_bool(parameter)? {
                                true
                            } else {
                                ops.bunch_read_bit(bunch)?
                            };
                            if present {
                                let metadata = ops.property_metadata(parameter)?;
                                ops.property_net_serialize(
                                    parameter,
                                    bunch,
                                    (*connection).package_map.cast(),
                                    params.add(metadata.offset as usize),
                                )?;
                            }
                        }
                        parameter = ops.function_param_next(parameter)?;
                    }
                    if !ignore {
                        ops.actor_set_client_demo_net_func((*channel).actor, true)?;
                        ops.actor_process_event((*channel).actor, function, params)?;
                    }
                    let mut property = (*function.cast::<UStruct>()).constructor_link;
                    while !property.is_null() {
                        let metadata = ops.property_metadata(property.cast())?;
                        if metadata.offset < params_size {
                            ops.property_destroy_value(
                                property.cast(),
                                params.add(metadata.offset as usize).cast(),
                            )?;
                        }
                        property = (*property.cast::<UProperty>()).constructor_link_next;
                    }
                    Ok(())
                })?;
            } else if !field_cache.is_null() {
                return Ok(());
            }
            if !field_cache.is_null() {
                rep_index = ops.bunch_read_int(bunch, max_index)?;
                bunch_error = ops.bunch_is_error(bunch)?;
                field_cache =
                    if bunch_error { ptr::null_mut() } else { ops.cache_from_index(class_cache, rep_index)? };
            }
        }
        if !driver.is_null()
            && server_connection == connection.cast()
            && (*connection).state == 2
            && (*(*channel).actor.cast::<AActor>()).b_net_owner()
            && ops.actor_is_player_pawn((*channel).actor)?
        {
            ops.actor_handle_client_player(connection, (*channel).actor)?;
        }
        Ok(())
    }
}

/// Shared `UActorChannel::ReplicateActor` protocol over native or Core leaves.
///
/// # Safety
/// `ch` and every reached engine record must remain live through the send scope.
pub(crate) unsafe fn actor_replicate_actor_with<O: ActorReplicateOps>(
    ch: *mut UActorChannel,
    ops: &mut O,
) -> Result<(), O::Error> {
    unsafe {
        let base = ch.cast::<UChannel>();
        if (*ch).actor.is_null() {
            ops.check_fail(c"Actor", 941)?;
        }
        if (*base).closing != 0 {
            ops.check_fail(c"!Closing", 942)?;
        }
        ops.with_out_bunch(base, 0, |ops, bunch| {
            if ops.out_bunch_is_error(bunch)? {
                return Ok(());
            }
            let conn = (*base).connection.cast::<UNetConnection>();
            let driver = (*conn).driver;
            let driver_struct = driver.cast::<UNetDriver>();
            if (*base).open_packet_id != crate::prim::INDEX_NONE {
                (*(*ch).actor.cast::<AActor>()).set_b_net_initial(false);
                if (*ch).spawn_acked == 0 && (*base).open_acked != 0 {
                    (*ch).spawn_acked = 1;
                    let count = ops.array_num(ptr::addr_of!((*ch).retirement))?;
                    for i in (0..count).rev() {
                        let retirement = ops.retirement_get(ch, i)?;
                        let packet = ops.retirement_out_packet(retirement)?;
                        let reliable = ops.retirement_reliable(retirement)?;
                        if packet != crate::prim::INDEX_NONE && reliable == 0 {
                            ops.array_add_unique_i32(ptr::addr_of_mut!((*ch).dirty), i)?;
                        }
                    }
                }
            } else {
                let (_, temporary, _, _) = ops.actor_flags((*ch).actor)?;
                (*(*ch).actor.cast::<AActor>()).set_b_net_initial(true);
                (*bunch).b_close = temporary as u8;
                (*bunch).b_reliable = (temporary == 0) as u8;
            }

            let actor_class = ops.actor_class((*ch).actor)?;
            let class_cache = ops.class_net_cache((*conn).package_map.cast(), actor_class)?;
            if class_cache.is_null() {
                ops.check_fail(c"ClassCache", 967)?;
            }

            (*(*ch).actor.cast::<AActor>()).set_b_net_owner(false);
            let mut top = (*ch).actor;
            while !(*top.cast::<AActor>()).owner.is_null() {
                top = (*top.cast::<AActor>()).owner;
            }
            let player =
                if ops.actor_is_player_pawn(top)? { ops.actor_player(top)? } else { ptr::null_mut() };
            let recording_demo = ops.driver_recording_demo(driver_struct)?;
            let server_connection = (*driver_struct).server_connection;
            if recording_demo {
                let client_demo = ops.actor_net_mode_client((*ch).actor)?;
                (*(*ch).actor.cast::<AActor>()).set_b_net_owner(if client_demo {
                    !player.is_null() && ops.player_is_viewport(player)?
                } else {
                    true
                });
            } else if !server_connection.is_null() {
                (*(*ch).actor.cast::<AActor>())
                    .set_b_net_owner(!player.is_null() && ops.player_is_viewport(player)?);
            } else {
                (*(*ch).actor.cast::<AActor>()).set_b_net_owner(player == conn.cast());
            }

            let actor_initial = (*(*ch).actor.cast::<AActor>()).b_net_initial();
            if actor_initial && (*base).opened_locally != 0 {
                let (_, _, is_static, no_delete) = ops.actor_flags((*ch).actor)?;
                if is_static != 0 || no_delete != 0 {
                    let mut serialized_actor = (*ch).actor;
                    ops.pm_serialize_object(
                        (*conn).package_map.cast(),
                        bunch,
                        ptr::addr_of_mut!(serialized_actor),
                    )?;
                } else {
                    let mut serialized_class = actor_class.cast();
                    ops.pm_serialize_object(
                        (*conn).package_map.cast(),
                        bunch,
                        ptr::addr_of_mut!(serialized_class),
                    )?;
                    let mut location = {
                        let loc = (*(*ch).actor.cast::<AActor>()).location;
                        [loc.x, loc.y, loc.z]
                    };
                    ops.out_bunch_serialize_vector(bunch, location.as_mut_ptr().cast())?;
                    if (*ch).recent.num != 0 {
                        (*(*ch).recent.data.cast::<AActor>()).location =
                            FVector { x: location[0], y: location[1], z: location[2] };
                    }
                }
            }

            let (_actual_role, actual_remote_role) = ops.actor_roles((*ch).actor)?;
            let mut remote_role = actual_remote_role as i32;
            const ROLE_AUTONOMOUS_PROXY: i32 = 3;
            const ROLE_SIMULATED_PROXY: i32 = 2;
            if remote_role == ROLE_AUTONOMOUS_PROXY {
                let instigator = (*(*ch).actor.cast::<AActor>()).instigator;
                let instigator_net_owner = if instigator.is_null() {
                    0
                } else {
                    i32::from((*instigator.cast::<AActor>()).b_net_owner())
                };
                let actor_net_owner = i32::from((*(*ch).actor.cast::<AActor>()).b_net_owner());
                if (!instigator.is_null() && instigator_net_owner == 0 && actor_net_owner == 0)
                    || recording_demo
                {
                    remote_role = ROLE_SIMULATED_PROXY;
                    (*(*ch).actor.cast::<AActor>()).remote_role = remote_role as u8;
                }
            }
            let is_pawn = (*(*ch).actor.cast::<AActor>()).b_is_pawn();
            (*(*ch).actor.cast::<AActor>())
                .set_b_simulated_pawn(is_pawn && remote_role == ROLE_SIMULATED_PROXY);

            let scoped = ops.with_mem_scope(|ops| {
                if (*ch).rep_eval.num != 0 {
                    ops.mem_zero((*ch).rep_eval.data.cast(), (*ch).rep_eval.num)?;
                }
                let retirement_count = ops.array_num(ptr::addr_of!((*ch).retirement))?;
                let reps = ops.mem_new_int(retirement_count)?;
                let compare_bin = if (*ch).recent.num != 0 {
                    (*ch).recent.data.cast()
                } else {
                    (*actor_class).defaults.data.cast()
                };
                let rep_property_count = (*class_cache).rep_properties.num;
                let retirement_data = (*ch).retirement.data.cast::<u8>();
                let (mut last_rep, _rep_count) = ops.actor_optimized_rep_list(
                    (*ch).actor,
                    compare_bin,
                    retirement_data.cast(),
                    reps,
                    (*conn).package_map.cast(),
                    (*ch).num_reps,
                )?;
                (*ch).num_reps += 1;

                if ops.actor_should_script_replicate((*ch).actor)? {
                    for field_index in 0..rep_property_count {
                        let field_cache = ops.cache_rep_property_at(class_cache, field_index)?;
                        let condition_index = (*field_cache).condition_index;
                        let eval = *(*ch).rep_eval.data.cast::<u8>().add(condition_index as usize);
                        if eval == 2 {
                            continue;
                        }
                        let property = (*field_cache).field.cast::<UProperty>();
                        let is_object_property = ops.property_is_object(property)?;
                        let metadata = ops.property_metadata(property)?;
                        for element in 0..metadata.array_dim {
                            let property_offset = metadata.offset + element * metadata.element_size;
                            let mut source = (*ch).actor.cast::<u8>().add(property_offset as usize);
                            if is_object_property
                                && !ops.can_serialize_object((*conn).package_map.cast(), source.cast())?
                            {
                                source = ptr::null_mut();
                            }
                            if !ops.property_identical(
                                property,
                                compare_bin.add(property_offset as usize),
                                source,
                            )? {
                                let mut eval_value = eval;
                                if eval & 2 == 0 {
                                    let (rep_owner, rep_offset) =
                                        ops.property_replicated_metadata(property)?;
                                    let owner_class = ops.property_owner_class(rep_owner.cast())?;
                                    let value =
                                        ops.frame_step_condition((*ch).actor, owner_class, rep_offset)?;
                                    eval_value = (value | 2) as u8;
                                    *(*ch).rep_eval.data.cast::<u8>().add(condition_index as usize) =
                                        eval_value;
                                }
                                if eval_value & 1 != 0 {
                                    *last_rep = metadata.index + element;
                                    last_rep = last_rep.add(1);
                                }
                            }
                        }
                    }
                }

                if ops.out_bunch_is_error(bunch)? {
                    ops.check_fail(c"!Bunch.IsError()", 1073)?;
                }

                let dirty_count = ops.array_num(ptr::addr_of!((*ch).dirty))?;
                for dirty_index in (0..dirty_count).rev() {
                    let dirty = *(*ch).dirty.data.cast::<i32>().add(dirty_index as usize);
                    let mut cursor = reps;
                    while cursor < last_rep && *cursor != dirty {
                        cursor = cursor.add(1);
                    }
                    if cursor == last_rep {
                        *last_rep = dirty;
                        last_rep = last_rep.add(1);
                    }
                }

                let mut filled_up = 0;
                let mut cursor = reps;
                while cursor < last_rep {
                    let rep_index = *cursor;
                    let record = ops.class_rep_record(actor_class, rep_index)?;
                    let (property, element) = ops.rep_record_metadata(record)?;
                    let metadata = ops.property_metadata(property)?;
                    let property_offset = metadata.offset + element * metadata.element_size;
                    let name_kind = ops.property_name_kind(property)?;
                    let field_cache = if name_kind == 1 {
                        ops.cache_from_field(class_cache, (*driver_struct).remote_role_property)?
                    } else if name_kind == 2 {
                        ops.cache_from_field(class_cache, (*driver_struct).role_property)?
                    } else {
                        ops.cache_from_field(class_cache, property.cast())?
                    };
                    if field_cache.is_null() {
                        ops.check_fail(c"FieldCache", 1105)?;
                    }

                    let max_index = ops.cache_max_index(class_cache)?;
                    let writer = bunch.cast::<hp2_abi::engine::generated::FBitWriter>();
                    let bit_mark = ((*writer).ar_is_error, (*writer).num);
                    let field_index = (*field_cache).field_net_index;
                    ops.bunch_write_int(bunch, field_index, max_index)?;
                    if metadata.array_dim != 1 {
                        ops.bunch_write_byte(bunch, element as u8)?;
                    }
                    let source = (*ch).actor.cast::<u8>().add(property_offset as usize);
                    let mapped =
                        ops.property_net_serialize(property, bunch, (*conn).package_map.cast(), source)?;
                    if !ops.out_bunch_is_error(bunch)? {
                        if (*ch).recent.num != 0 {
                            let recent = (*ch).recent.data.cast::<u8>().add(property_offset as usize);
                            if mapped {
                                ops.property_copy_single(property, recent, source)?;
                            } else {
                                ops.mem_zero(recent, metadata.element_size)?;
                            }
                        }
                        ops.actor_level_num_reps_add((*ch).actor)?;
                    } else {
                        ops.bunch_mark_pop(bunch, bit_mark.0, bit_mark.1)?;
                        last_rep = cursor;
                        filled_up = 1;
                        break;
                    }
                    cursor = cursor.add(1);
                }

                let num_bits = ops.mark_num_bits(bunch)?;
                if num_bits != 0 {
                    let packet_id = ops.send_bunch(base, bunch, 1)?;
                    let mut rep = reps;
                    while rep < last_rep {
                        ops.array_remove_item_i32(ptr::addr_of_mut!((*ch).dirty), *rep)?;
                        let retirement = ops.retirement_get(ch, *rep)?;
                        ops.retirement_set_out(ch, *rep, packet_id)?;
                        ops.retirement_set_reliable(retirement, (*bunch).b_reliable as i32)?;
                        rep = rep.add(1);
                    }
                    let (_, temporary, _, _) = ops.actor_flags((*ch).actor)?;
                    if temporary != 0 {
                        ops.conn_add_sent_temporary(conn, (*ch).actor)?;
                    }
                }
                if filled_up == 0 {
                    ops.driver_time_into(driver_struct, (*ch).last_update_time.as_mut_ptr())?;
                }
                Ok(())
            });
            if scoped.is_err() {
                // A predicate error leaves the temporary demo-recording RemoteRole substitution undone.
                (*(*ch).actor.cast::<AActor>()).remote_role = actual_remote_role;
            }
            scoped?;
            (*(*ch).actor.cast::<AActor>()).set_b_net_owner(false);
            (*(*ch).actor.cast::<AActor>()).remote_role = actual_remote_role;
            Ok(())
        })
    }
}
