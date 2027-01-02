//! `NativeActorOps`: the service-table leaves behind the actor channel policies, and
//! the native actor channel entry points.

use super::*;

struct NativeActorOps<'a> {
    services: &'a Hp2NetChanServices,
}

impl ActorSetActorOps for NativeActorOps<'_> {
    type Error = Thrown;
    unsafe fn check_fail(&mut self, expression: &'static std::ffi::CStr, line: i32) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_check_failed)(
                expression.as_ptr(),
                c"UnChan.cpp".as_ptr().cast(),
                line
            ));
            Err(Thrown)
        }
    }
    unsafe fn actor_class(&mut self, actor: *mut c_void) -> Result<*mut UClass, Thrown> {
        unsafe {
            let mut class = ptr::null_mut();
            call!((self.services.chan_actor_get_class)(actor, &mut class));
            Ok(class.cast())
        }
    }
    unsafe fn class_net_cache(
        &mut self,
        map: *mut UPackageMap,
        class: *mut UClass,
    ) -> Result<*mut FClassNetCache, Thrown> {
        unsafe {
            let mut cache = ptr::null_mut();
            call!((self.services.chan_map_class_cache)(map.cast(), class.cast(), &mut cache));
            Ok(cache.cast())
        }
    }
    unsafe fn actor_channel_set(
        &mut self,
        connection: *mut UNetConnection,
        actor: *mut c_void,
        channel: *mut UActorChannel,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_actor_channels_set)(
                ptr::addr_of_mut!((*connection).actor_channels).cast(),
                actor,
                channel.cast()
            ));
            Ok(())
        }
    }
    unsafe fn rep_eval_add_zeroed(&mut self, channel: *mut UActorChannel, count: i32) -> Result<(), Thrown> {
        unsafe {
            let mut start = 0;
            call!((self.services.chan_array_add_zeroed)(
                ptr::addr_of_mut!((*channel).rep_eval),
                count,
                &mut start
            ));
            Ok(())
        }
    }
    unsafe fn actor_flags(&mut self, actor: *mut c_void) -> Result<(i32, i32, i32, i32), Thrown> {
        unsafe {
            let (mut valid, mut temporary, mut is_static, mut no_delete) = (0, 0, 0, 0);
            call!((self.services.chan_actor_flags)(
                actor,
                &mut valid,
                &mut temporary,
                &mut is_static,
                &mut no_delete
            ));
            Ok((valid, temporary, is_static, no_delete))
        }
    }
    unsafe fn recent_add(&mut self, channel: *mut UActorChannel, size: i32) -> Result<*mut u8, Thrown> {
        unsafe {
            let mut start = 0;
            call!((self.services.chan_recent_add)(ptr::addr_of_mut!((*channel).recent), size, &mut start));
            Ok((*channel).recent.data.cast::<u8>().add(start as usize))
        }
    }
    unsafe fn object_init_properties(
        &mut self,
        data: *mut u8,
        size: i32,
        class: *mut UClass,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_object_init_properties)(data, size, class.cast()));
            Ok(())
        }
    }
    unsafe fn property_metadata(
        &mut self,
        property: *mut UProperty,
    ) -> Result<ActorPropertyMetadata, Thrown> {
        unsafe {
            let (mut offset, mut element_size, mut array_dim, mut index, mut flags) = (0, 0, 0, 0, 0);
            call!((self.services.chan_property_metadata)(
                property.cast(),
                &mut offset,
                &mut element_size,
                &mut array_dim,
                &mut index,
                &mut flags
            ));
            Ok(ActorPropertyMetadata { offset, element_size, array_dim, index, flags })
        }
    }
    unsafe fn property_bool_mask(&mut self, property: *mut UProperty) -> Result<u32, Thrown> {
        unsafe { Ok((*property.cast::<UBoolProperty>()).bit_mask) }
    }
    unsafe fn property_is_bool(&mut self, property: *mut UProperty) -> Result<bool, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_property_is_bool)(property.cast(), &mut value));
            Ok(value != 0)
        }
    }
    unsafe fn property_destroy_value(
        &mut self,
        property: *mut UProperty,
        data: *mut c_void,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_property_destroy_value)(property.cast(), data.cast()));
            Ok(())
        }
    }
    unsafe fn mem_zero(&mut self, data: *mut u8, size: i32) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_mem_zero)(data, size));
            Ok(())
        }
    }
    unsafe fn retirement_empty(&mut self, channel: *mut UActorChannel, count: i32) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_retirement_empty)(ptr::addr_of_mut!((*channel).retirement), count));
            Ok(())
        }
    }
    unsafe fn retirement_num(&mut self, channel: *mut UActorChannel) -> Result<i32, Thrown> {
        unsafe {
            let mut count = 0;
            call!((self.services.chan_array_num)(ptr::addr_of!((*channel).retirement), &mut count));
            Ok(count)
        }
    }
    unsafe fn retirement_add(&mut self, channel: *mut UActorChannel) -> Result<(), Thrown> {
        unsafe {
            let mut index = 0;
            call!((self.services.chan_retirement_add)(ptr::addr_of_mut!((*channel).retirement), &mut index));
            Ok(())
        }
    }
}

impl ActorReceiveOps for NativeActorOps<'_> {
    unsafe fn invalid_new_channel_packet(&mut self, bunch: *mut FInBunch) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_log_invalid_new_channel_packet)(
                (*bunch).b_open as i32,
                (*bunch).b_close as i32,
                (*bunch).b_reliable as i32
            ));
            Ok(())
        }
    }
    unsafe fn serialize_object(&mut self, bunch: *mut FInBunch) -> Result<*mut c_void, Thrown> {
        unsafe {
            let mut object = ptr::null_mut();
            call!((self.services.chan_bunch_serialize_object)(bunch, &mut object));
            Ok(object)
        }
    }
    unsafe fn object_is_actor(&mut self, object: *mut c_void) -> Result<bool, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_object_is_actor)(object, &mut value));
            Ok(value != 0)
        }
    }
    unsafe fn object_is_class(&mut self, object: *mut c_void) -> Result<bool, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_object_is_class)(object, &mut value));
            Ok(value != 0)
        }
    }
    unsafe fn class_is_actor_subclass(&mut self, class: *mut c_void) -> Result<bool, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_class_is_actor_subclass)(class, &mut value));
            Ok(value != 0)
        }
    }
    unsafe fn log_invalid_actor_class(&mut self) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_log_invalid_actor_class)());
            Ok(())
        }
    }
    unsafe fn serialize_vector(&mut self, bunch: *mut FInBunch) -> Result<FVector, Thrown> {
        unsafe {
            let mut value = FVector { x: 0.0, y: 0.0, z: 0.0 };
            call!((self.services.chan_bunch_serialize_vector)(bunch, (&mut value as *mut FVector).cast()));
            Ok(value)
        }
    }
    unsafe fn spawn_actor(
        &mut self,
        level: *mut c_void,
        class: *mut c_void,
        location: FVector,
    ) -> Result<*mut c_void, Thrown> {
        unsafe {
            crate::level_spawn_actor::virtual_spawn_actor(
                level,
                class,
                FName { index: 0 },
                ptr::null_mut(),
                ptr::null_mut(),
                location,
                FRotator { pitch: 0, yaw: 0, roll: 0 },
                ptr::null_mut(),
                1,
                1,
            )
            .map(|actor| actor as *mut c_void)
            .map_err(|_| Thrown)
        }
    }
    unsafe fn log_actor_not_spawned(&mut self) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_log_actor_not_spawned)());
            Ok(())
        }
    }
    unsafe fn actor_pre_net_receive(&mut self, actor: *mut c_void) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_actor_pre_net_receive)(actor));
            Ok(())
        }
    }
    unsafe fn actor_post_net_receive(&mut self, actor: *mut c_void) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_actor_post_net_receive)(actor));
            Ok(())
        }
    }
    unsafe fn actor_post_net_begin_play(&mut self, actor: *mut c_void) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_actor_post_net_begin_play)(actor));
            Ok(())
        }
    }
    unsafe fn actor_is_player_pawn(&mut self, actor: *mut c_void) -> Result<bool, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_actor_is_player_pawn)(actor, &mut value));
            Ok(value != 0)
        }
    }
    unsafe fn actor_player(&mut self, actor: *mut c_void) -> Result<*mut c_void, Thrown> {
        unsafe {
            let mut player = ptr::null_mut();
            call!((self.services.chan_actor_player)(actor, &mut player));
            Ok(player)
        }
    }
    unsafe fn player_is_viewport(&mut self, player: *mut c_void) -> Result<bool, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_player_is_viewport)(player, &mut value));
            Ok(value != 0)
        }
    }
    unsafe fn cache_max_index(&mut self, cache: *mut FClassNetCache) -> Result<i32, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_cache_max_index)(cache.cast(), &mut value));
            Ok(value)
        }
    }
    unsafe fn bunch_read_int(&mut self, bunch: *mut FInBunch, max_index: i32) -> Result<i32, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_bunch_read_int)(bunch, max_index, &mut value));
            Ok(value)
        }
    }
    unsafe fn bunch_is_error(&mut self, bunch: *mut FInBunch) -> Result<bool, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_bunch_is_error)(bunch, &mut value));
            Ok(value != 0)
        }
    }
    unsafe fn cache_from_index(
        &mut self,
        cache: *mut FClassNetCache,
        index: i32,
    ) -> Result<*mut FFieldNetCache, Thrown> {
        unsafe {
            let mut field = ptr::null_mut();
            call!((self.services.chan_cache_from_index)(cache.cast(), index, &mut field));
            Ok(field.cast())
        }
    }
    unsafe fn field_kind(&mut self, field: *mut c_void) -> Result<i32, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_field_kind)(field, &mut value));
            Ok(value)
        }
    }
    unsafe fn property_owner_class(&mut self, property: *mut UProperty) -> Result<*mut UClass, Thrown> {
        unsafe {
            let mut class = ptr::null_mut();
            call!((self.services.chan_property_owner_class)(property.cast(), &mut class));
            Ok(class.cast())
        }
    }
    unsafe fn actor_roles(&mut self, actor: *mut c_void) -> Result<(u8, u8), Thrown> {
        unsafe {
            let (mut role, mut remote) = (0, 0);
            call!((self.services.chan_actor_get_roles)(actor, &mut role, &mut remote));
            Ok((role as u8, remote as u8))
        }
    }
    unsafe fn frame_step_condition(
        &mut self,
        actor: *mut c_void,
        owner_class: *mut UClass,
        offset: i32,
    ) -> Result<u32, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_frame_step_condition)(
                actor,
                owner_class.cast(),
                offset,
                ptr::null_mut(),
                &mut value
            ));
            Ok(value)
        }
    }
    unsafe fn retirement_get(
        &mut self,
        channel: *mut UActorChannel,
        index: i32,
    ) -> Result<*mut c_void, Thrown> {
        unsafe {
            let mut value = ptr::null_mut();
            call!((self.services.chan_retirement_get)(
                ptr::addr_of_mut!((*channel).retirement).cast(),
                index,
                &mut value
            ));
            Ok(value)
        }
    }
    unsafe fn retirement_in_packet(&mut self, retirement: *mut c_void) -> Result<i32, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_retirement_in_packet)(retirement, &mut value));
            Ok(value)
        }
    }
    unsafe fn retirement_set_in_packet(
        &mut self,
        retirement: *mut c_void,
        packet: i32,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_retirement_set_in_packet)(retirement, packet));
            Ok(())
        }
    }
    unsafe fn with_network_mem_scope<T>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<T, Thrown>,
    ) -> Result<T, Thrown> {
        unsafe {
            let scope = NetworkMemScope::new((self.services.chan_mem_stack)());
            let result = body(self);
            drop(scope);
            result
        }
    }
    unsafe fn mem_new_zeroed(&mut self, size: i32) -> Result<*mut u8, Thrown> {
        unsafe {
            let mut value = ptr::null_mut();
            call!((self.services.chan_mem_new_zeroed)(size, &mut value));
            Ok(value)
        }
    }
    unsafe fn property_net_serialize(
        &mut self,
        property: *mut UProperty,
        bunch: *mut FInBunch,
        map: *mut UPackageMap,
        data: *mut u8,
    ) -> Result<(), Thrown> {
        unsafe {
            let mut mapped = 0;
            call!((self.services.chan_property_net_serialize)(
                property.cast(),
                bunch.cast(),
                map.cast(),
                data,
                &mut mapped
            ));
            Ok(())
        }
    }
    unsafe fn property_copy_single(
        &mut self,
        property: *mut UProperty,
        destination: *mut u8,
        source: *mut u8,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_property_copy_single)(property.cast(), destination, source));
            Ok(())
        }
    }
    unsafe fn bunch_serialize_byte(&mut self, bunch: *mut FInBunch) -> Result<u8, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_bunch_serialize_byte)(bunch, &mut value));
            Ok(value)
        }
    }
    unsafe fn field_name(&mut self, field: *mut c_void) -> Result<i32, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_field_name)(field, (&mut value as *mut i32).cast()));
            Ok(value)
        }
    }
    unsafe fn function_find(&mut self, actor: *mut c_void, name: i32) -> Result<*mut UFunction, Thrown> {
        unsafe {
            let mut name = name;
            let mut function = ptr::null_mut();
            call!((self.services.chan_function_find)(actor, (&mut name as *mut i32).cast(), &mut function));
            Ok(function.cast())
        }
    }
    unsafe fn function_super(&mut self, function: *mut UFunction) -> Result<*mut UFunction, Thrown> {
        unsafe {
            let mut parent = ptr::null_mut();
            call!((self.services.chan_function_super)(function.cast(), &mut parent));
            Ok(parent.cast())
        }
    }
    unsafe fn function_metadata(&mut self, function: *mut UFunction) -> Result<(*mut UClass, i32), Thrown> {
        unsafe {
            let (mut class, mut size) = (ptr::null_mut(), 0);
            let (mut metadata_a, mut metadata_b) = (ptr::null_mut(), ptr::null_mut());
            call!((self.services.chan_function_metadata)(
                function.cast(),
                &mut class,
                &mut size,
                &mut metadata_a,
                &mut metadata_b
            ));
            Ok((class.cast(), size))
        }
    }
    unsafe fn log_received_unwanted_function(&mut self, name: i32, actor: *mut c_void) -> Result<(), Thrown> {
        unsafe {
            let mut name = name;
            call!((self.services.chan_log_received_unwanted_function)((&mut name as *mut i32).cast(), actor));
            Ok(())
        }
    }
    unsafe fn function_param_first(&mut self, function: *mut UFunction) -> Result<*mut UProperty, Thrown> {
        unsafe {
            let mut parameter = ptr::null_mut();
            call!((self.services.chan_function_param_first)(function.cast(), &mut parameter));
            Ok(parameter.cast())
        }
    }
    unsafe fn function_param_next(&mut self, parameter: *mut UProperty) -> Result<*mut UProperty, Thrown> {
        unsafe {
            let mut next = ptr::null_mut();
            call!((self.services.chan_function_param_next)(parameter.cast(), &mut next));
            Ok(next.cast())
        }
    }
    unsafe fn object_to_index(&mut self, map: *mut UPackageMap, object: *mut c_void) -> Result<i32, Thrown> {
        unsafe {
            let mut index = crate::prim::INDEX_NONE;
            call!((self.services.chan_object_to_index)(map.cast(), object, &mut index));
            Ok(index)
        }
    }
    unsafe fn bunch_read_bit(&mut self, bunch: *mut FInBunch) -> Result<bool, Thrown> {
        unsafe {
            let mut value = 0;
            call!((self.services.chan_bunch_read_bit)(bunch, &mut value));
            Ok(value != 0)
        }
    }
    unsafe fn actor_set_client_demo_net_func(
        &mut self,
        actor: *mut c_void,
        value: bool,
    ) -> Result<(), Thrown> {
        unsafe {
            (*actor.cast::<AActor>()).set_b_client_demo_net_func(value);
            Ok(())
        }
    }
    unsafe fn actor_process_event(
        &mut self,
        actor: *mut c_void,
        function: *mut UFunction,
        parameters: *mut u8,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_actor_process_event)(actor, function.cast(), parameters));
            Ok(())
        }
    }
    unsafe fn actor_handle_client_player(
        &mut self,
        connection: *mut UNetConnection,
        actor: *mut c_void,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_actor_handle_client_player)(connection.cast(), actor));
            Ok(())
        }
    }
}

impl ActorReplicateOps for NativeActorOps<'_> {
    unsafe fn with_out_bunch<T>(
        &mut self,
        channel: *mut UChannel,
        close: i32,
        body: impl FnOnce(&mut Self, *mut FOutBunch) -> Result<T, Thrown>,
    ) -> Result<T, Thrown> {
        let services = self.services;
        unsafe { net_bunch::with_out(&services.bunches, channel, close, |bunch| body(self, bunch)) }
    }

    unsafe fn with_mem_scope<T>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<T, Thrown>,
    ) -> Result<T, Thrown> {
        unsafe {
            let scope = NetworkMemScope::new((self.services.chan_mem_stack)());
            let result = body(self);
            drop(scope);
            result
        }
    }

    unsafe fn out_bunch_is_error(&mut self, bunch: *mut FOutBunch) -> Result<bool, Thrown> {
        let mut error = 0;
        unsafe {
            call!((self.services.chan_out_bunch_is_error)(bunch, &mut error));
        }
        Ok(error != 0)
    }

    unsafe fn array_num(&mut self, array: *const TArrayRaw) -> Result<i32, Thrown> {
        let mut count = 0;
        unsafe {
            call!((self.services.chan_array_num)(array, &mut count));
        }
        Ok(count)
    }

    unsafe fn retirement_get(
        &mut self,
        channel: *mut UActorChannel,
        index: i32,
    ) -> Result<*mut c_void, Thrown> {
        let mut retirement = ptr::null_mut();
        unsafe {
            call!((self.services.chan_retirement_get)(
                ptr::addr_of_mut!((*channel).retirement).cast(),
                index,
                &mut retirement
            ));
        }
        Ok(retirement)
    }

    unsafe fn retirement_out_packet(&mut self, retirement: *mut c_void) -> Result<i32, Thrown> {
        let mut packet = 0;
        unsafe {
            call!((self.services.chan_retirement_out_packet)(retirement, &mut packet));
        }
        Ok(packet)
    }

    unsafe fn retirement_reliable(&mut self, retirement: *mut c_void) -> Result<i32, Thrown> {
        let mut reliable = 0;
        unsafe {
            call!((self.services.chan_retirement_reliable)(retirement, &mut reliable));
        }
        Ok(reliable)
    }

    unsafe fn array_add_unique_i32(&mut self, array: *mut TArrayRaw, value: i32) -> Result<(), Thrown> {
        let mut inserted = 0;
        unsafe {
            call!((self.services.chan_array_add_unique_i32)(array, value, &mut inserted));
        }
        Ok(())
    }

    unsafe fn actor_is_player_pawn(&mut self, actor: *mut c_void) -> Result<bool, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_actor_is_player_pawn)(actor, &mut value));
        }
        Ok(value != 0)
    }

    unsafe fn actor_player(&mut self, actor: *mut c_void) -> Result<*mut c_void, Thrown> {
        let mut player = ptr::null_mut();
        unsafe {
            call!((self.services.chan_actor_player)(actor, &mut player));
        }
        Ok(player)
    }

    unsafe fn player_is_viewport(&mut self, player: *mut c_void) -> Result<bool, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_player_is_viewport)(player, &mut value));
        }
        Ok(value != 0)
    }

    unsafe fn driver_recording_demo(&mut self, driver: *mut UNetDriver) -> Result<bool, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_driver_recording_demo)(driver.cast(), &mut value));
        }
        Ok(value != 0)
    }

    unsafe fn actor_net_mode_client(&mut self, actor: *mut c_void) -> Result<bool, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_actor_net_mode_client)(actor, &mut value));
        }
        Ok(value != 0)
    }

    unsafe fn pm_serialize_object(
        &mut self,
        map: *mut UPackageMap,
        bunch: *mut FOutBunch,
        object: *mut *mut c_void,
    ) -> Result<bool, Thrown> {
        unsafe {
            call!((self.services.chan_pm_serialize_object)(map.cast(), bunch.cast(), object));
        }
        Ok(true)
    }

    unsafe fn out_bunch_serialize_vector(
        &mut self,
        bunch: *mut FOutBunch,
        vector: *mut FVector,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_out_bunch_serialize_vector)(bunch, vector.cast()));
        }
        Ok(())
    }

    unsafe fn actor_roles(&mut self, actor: *mut c_void) -> Result<(u8, u8), Thrown> {
        let (mut role, mut remote) = (0, 0);
        unsafe {
            call!((self.services.chan_actor_get_roles)(actor, &mut role, &mut remote));
        }
        Ok((role as u8, remote as u8))
    }

    unsafe fn mem_new_int(&mut self, count: i32) -> Result<*mut i32, Thrown> {
        let mut value = ptr::null_mut();
        unsafe {
            call!((self.services.chan_mem_new_int)(count, &mut value));
        }
        Ok(value)
    }

    unsafe fn actor_optimized_rep_list(
        &mut self,
        actor: *mut c_void,
        compare: *mut u8,
        retirement: *mut c_void,
        reps: *mut i32,
        map: *mut UPackageMap,
        num_reps: i32,
    ) -> Result<(*mut i32, i32), Thrown> {
        let mut last = ptr::null_mut();
        let mut count = 0;
        unsafe {
            call!((self.services.chan_actor_optimized_rep_list)(
                actor,
                compare,
                retirement,
                reps,
                map.cast(),
                num_reps,
                &mut last,
                &mut count,
            ));
        }
        Ok((last, count))
    }

    unsafe fn actor_should_script_replicate(&mut self, actor: *mut c_void) -> Result<bool, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_actor_should_script_replicate)(actor, &mut value));
        }
        Ok(value != 0)
    }

    unsafe fn cache_rep_property_at(
        &mut self,
        cache: *mut FClassNetCache,
        index: i32,
    ) -> Result<*mut FFieldNetCache, Thrown> {
        let mut field = ptr::null_mut();
        unsafe {
            call!((self.services.chan_cache_rep_property_at)(cache.cast(), index, &mut field));
        }
        Ok(field.cast())
    }

    unsafe fn property_is_object(&mut self, property: *mut UProperty) -> Result<bool, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_property_is_object)(property.cast(), &mut value));
        }
        Ok(value != 0)
    }

    unsafe fn can_serialize_object(
        &mut self,
        map: *mut UPackageMap,
        object_value: *mut c_void,
    ) -> Result<bool, Thrown> {
        // `ChanCanSerializeObject` takes the object, while the channel body
        // holds the property slot.
        let object = unsafe { object_value.cast::<*mut c_void>().read_unaligned() };
        let mut value = 0;
        unsafe {
            call!((self.services.chan_can_serialize_object)(map.cast(), object, &mut value));
        }
        Ok(value != 0)
    }

    unsafe fn property_identical(
        &mut self,
        property: *mut UProperty,
        a: *mut u8,
        b: *mut u8,
    ) -> Result<bool, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_property_identical)(property.cast(), a, b, &mut value));
        }
        Ok(value != 0)
    }

    unsafe fn property_replicated_metadata(
        &mut self,
        property: *mut UProperty,
    ) -> Result<(*mut c_void, i32), Thrown> {
        let mut owner = ptr::null_mut();
        let mut offset = 0;
        unsafe {
            call!((self.services.chan_property_replicated_metadata)(
                property.cast(),
                &mut owner,
                &mut offset
            ));
        }
        Ok((owner, offset))
    }

    unsafe fn property_owner_class(&mut self, property: *mut UProperty) -> Result<*mut UClass, Thrown> {
        let mut class = ptr::null_mut();
        unsafe {
            call!((self.services.chan_property_owner_class)(property.cast(), &mut class));
        }
        Ok(class.cast())
    }

    unsafe fn frame_step_condition(
        &mut self,
        actor: *mut c_void,
        owner_class: *mut UClass,
        offset: i32,
    ) -> Result<u32, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_frame_step_condition)(
                actor,
                owner_class.cast(),
                offset,
                ptr::null_mut(),
                &mut value
            ));
        }
        Ok(value)
    }

    unsafe fn class_rep_record(&mut self, class: *mut UClass, index: i32) -> Result<*mut c_void, Thrown> {
        let mut record = ptr::null_mut();
        unsafe {
            call!((self.services.chan_class_rep_record)(class.cast(), index, &mut record));
        }
        Ok(record)
    }

    unsafe fn rep_record_metadata(&mut self, record: *mut c_void) -> Result<(*mut UProperty, i32), Thrown> {
        let mut property = ptr::null_mut();
        let mut index = 0;
        unsafe {
            call!((self.services.chan_rep_record_metadata)(record, &mut property, &mut index));
        }
        Ok((property.cast(), index))
    }

    unsafe fn property_name_kind(&mut self, property: *mut UProperty) -> Result<i32, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_property_name_kind)(property.cast(), &mut value));
        }
        Ok(value)
    }

    unsafe fn cache_from_field(
        &mut self,
        cache: *mut FClassNetCache,
        field: *mut c_void,
    ) -> Result<*mut FFieldNetCache, Thrown> {
        let mut result = ptr::null_mut();
        unsafe {
            call!((self.services.chan_cache_from_field)(cache.cast(), field, &mut result));
        }
        Ok(result.cast())
    }

    unsafe fn cache_max_index(&mut self, cache: *mut FClassNetCache) -> Result<i32, Thrown> {
        let mut value = 0;
        unsafe {
            call!((self.services.chan_cache_max_index)(cache.cast(), &mut value));
        }
        Ok(value)
    }

    unsafe fn bunch_write_int(
        &mut self,
        bunch: *mut FOutBunch,
        value: i32,
        max_index: i32,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_bunch_write_int)(bunch, value, max_index));
        }
        Ok(())
    }

    unsafe fn bunch_write_byte(&mut self, bunch: *mut FOutBunch, value: u8) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_bunch_write_byte)(bunch, value));
        }
        Ok(())
    }

    unsafe fn property_net_serialize(
        &mut self,
        property: *mut UProperty,
        bunch: *mut FOutBunch,
        package_map: *mut UPackageMap,
        data: *mut u8,
    ) -> Result<bool, Thrown> {
        let mut mapped = 0;
        unsafe {
            call!((self.services.chan_property_net_serialize)(
                property.cast(),
                bunch.cast(),
                package_map.cast(),
                data,
                &mut mapped,
            ));
        }
        Ok(mapped != 0)
    }

    unsafe fn property_copy_single(
        &mut self,
        property: *mut UProperty,
        destination: *mut u8,
        source: *mut u8,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_property_copy_single)(property.cast(), destination, source));
        }
        Ok(())
    }

    unsafe fn actor_level_num_reps_add(&mut self, actor: *mut c_void) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_actor_level_num_reps_add)(actor));
        }
        Ok(())
    }

    unsafe fn bunch_mark_pop(
        &mut self,
        bunch: *mut FOutBunch,
        overflowed: i32,
        num: i32,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_bunch_mark_pop)(bunch, overflowed, num));
        }
        Ok(())
    }

    unsafe fn mark_num_bits(&mut self, bunch: *mut FOutBunch) -> Result<i32, Thrown> {
        let mut bits = 0;
        unsafe {
            call!((self.services.chan_mark_num_bits)(bunch.cast(), &mut bits));
        }
        Ok(bits)
    }

    unsafe fn send_bunch(
        &mut self,
        channel: *mut UChannel,
        bunch: *mut FOutBunch,
        merge: i32,
    ) -> Result<i32, Thrown> {
        unsafe { channel_send_bunch(self.services, channel, bunch, merge) }
    }

    unsafe fn array_remove_item_i32(&mut self, array: *mut TArrayRaw, index: i32) -> Result<(), Thrown> {
        let mut removed = 0;
        unsafe {
            call!((self.services.chan_array_remove_item_i32)(array, index, &mut removed));
        }
        Ok(())
    }

    unsafe fn retirement_set_out(
        &mut self,
        channel: *mut UActorChannel,
        index: i32,
        packet: i32,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_retirement_set_out)(
                ptr::addr_of_mut!((*channel).retirement).cast(),
                index,
                packet
            ));
        }
        Ok(())
    }

    unsafe fn retirement_set_reliable(
        &mut self,
        retirement: *mut c_void,
        reliable: i32,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_retirement_set_reliable)(retirement, reliable));
        }
        Ok(())
    }

    unsafe fn conn_add_sent_temporary(
        &mut self,
        connection: *mut UNetConnection,
        actor: *mut c_void,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_conn_add_sent_temporary)(connection.cast(), actor));
        }
        Ok(())
    }

    unsafe fn driver_time_into(
        &mut self,
        driver: *mut UNetDriver,
        destination: *mut u8,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_driver_time_into)(driver.cast(), destination));
        }
        Ok(())
    }
}

/// `UActorChannel::SetActor`: binds `actor` and builds its replication state.
///
/// # Safety
/// `ch` must be a live, open `UActorChannel` with no actor bound, whose connection
/// and package map are live; `actor` must be a live actor of a class with valid
/// defaults and replication metadata. `s` must be the initialized `GHp2NetChanServices`.
pub unsafe fn actor_set_actor(
    s: &Hp2NetChanServices,
    ch: *mut UActorChannel,
    actor: *mut c_void,
) -> Result<(), Thrown> {
    unsafe {
        let mut ops = NativeActorOps { services: s };
        set_actor_with(ch, actor, &mut ops)
    }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn actor_received_bunch(
    s: &Hp2NetChanServices,
    ch: *mut UActorChannel,
    bunch: *mut FInBunch,
) -> Result<(), Thrown> {
    unsafe {
        let mut ops = NativeActorOps { services: s };
        actor_received_bunch_with(ch, bunch, &mut ops)
    }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn actor_replicate_actor(s: &Hp2NetChanServices, ch: *mut UActorChannel) -> Result<(), Thrown> {
    unsafe {
        let mut ops = NativeActorOps { services: s };
        actor_replicate_actor_with(ch, &mut ops)
    }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `Hp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn actor_describe(
    s: &Hp2NetChanServices,
    ch: *mut UActorChannel,
    out: *mut c_void,
) -> Result<(), Thrown> {
    unsafe { describe_actor_with(&mut NativeDescriptionOps { services: s, output: out }, ch) }
}
