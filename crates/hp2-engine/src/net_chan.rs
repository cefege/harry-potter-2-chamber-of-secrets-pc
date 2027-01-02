//! Rust entry points for `UnChan.cpp`.
//!
//! Rust owns bunch allocation, buffers, copies and scoped FString/mark values.
//! C++ retains SDK archive identity and guarded typed engine calls.
//! Every `chan_*` callback which can execute engine code returns the
//! `Hp2FfiCall` status: zero succeeds and nonzero means that a C++ exception
//! was captured. Cleanup still runs and preserves the first captured error.
use crate::channel_owner::{self, CloseOps};
use crate::net_bunch::{self, Hp2NetBunchServices};
use hp2_abi::FVector;
use hp2_abi::engine::generated::{
    AActor, FClassNetCache, FFieldNetCache, FInBunch, FMemStack, FName, FOutBunch, FRotator, TArrayRaw,
    UActorChannel, UBoolProperty, UChannel, UClass, UDownload, UFileChannel, UFunction, UNetConnection,
    UNetDriver, UPackageMap, UProperty, UStruct,
};
use std::{
    ffi::{c_char, c_void},
    ptr,
};

#[derive(Clone, Copy, Debug)]
pub struct Thrown;

/// Base-channel tick and packet-readiness primitives shared by native and Core
/// channel owners. The protocol sequencing remains in the generic policies below.
pub trait ChannelTickOps {
    type Error;

    /// Reports a failed `UnChan.cpp` assertion through the implementation's error channel.
    ///
    /// # Safety
    /// For native services, `self` must hold valid C++ thunks; `expression` is only
    /// read for the duration of the call.
    unsafe fn check_failed(&self, expression: &std::ffi::CStr, line: i32) -> Result<(), Self::Error>;
    /// Returns seconds elapsed between the stored `FTime` at `time` and `driver.Time`.
    ///
    /// # Safety
    /// `driver` must be a live `UNetDriver` and `time` must be readable for 8 bytes
    /// (an `FTime`, possibly unaligned).
    unsafe fn driver_time_since(&self, driver: *mut UNetDriver, time: *const u8) -> Result<f32, Self::Error>;
    /// Resends `bunch` through `UNetConnection::SendRawBunch` without merging.
    ///
    /// # Safety
    /// `connection` must be a live `UNetConnection` with initialized packet state
    /// and `bunch` a live initialized `FOutBunch`.
    unsafe fn send_raw_bunch(
        &self,
        connection: *mut UNetConnection,
        bunch: *mut FOutBunch,
    ) -> Result<(), Self::Error>;
    /// Returns `UNetConnection::IsNetReady(saturate)`.
    ///
    /// # Safety
    /// `connection` must be a live `UNetConnection` with initialized packet state.
    unsafe fn connection_is_net_ready(
        &self,
        connection: *mut UNetConnection,
        saturate: i32,
    ) -> Result<i32, Self::Error>;
    /// Returns the number of bits pending in the connection's `Out` writer.
    ///
    /// # Safety
    /// `connection` must be a live `UNetConnection` whose `Out` writer is initialized.
    unsafe fn connection_out_num_bits(&self, connection: *mut UNetConnection) -> Result<i32, Self::Error>;
}

/// File-channel send operations around the shared Tick/packet/chunk policy.
pub trait FileTickOps: ChannelTickOps {
    /// Returns the file size of the package map entry `package_index`.
    ///
    /// # Safety
    /// `connection` must be a live `UNetConnection` whose package map is live;
    /// `package_index` is range-checked by the implementation.
    unsafe fn package_file_size(
        &self,
        connection: *mut UNetConnection,
        package_index: i32,
    ) -> Result<i32, Self::Error>;
    /// Reads `count` bytes from the send-file archive into `data`.
    ///
    /// # Safety
    /// `archive` must be the channel's live send-file archive (`SendFileAr`) and
    /// `data` must be writable for `count` bytes.
    unsafe fn archive_serialize(
        &self,
        archive: *mut c_void,
        data: *mut u8,
        count: i32,
    ) -> Result<(), Self::Error>;
    /// Returns whether the send-file archive has failed.
    ///
    /// # Safety
    /// `archive` must be the channel's live send-file archive.
    unsafe fn archive_is_error(&self, archive: *mut c_void) -> Result<bool, Self::Error>;
    /// Appends `count` bytes from `data` to the outgoing bunch.
    ///
    /// # Safety
    /// `bunch` must be a live initialized `FOutBunch` and `data` readable for
    /// `count` bytes, not overlapping the bunch buffer.
    unsafe fn bunch_serialize_bytes(
        &self,
        bunch: *mut FOutBunch,
        data: *mut u8,
        count: i32,
    ) -> Result<(), Self::Error>;
    /// Returns whether the outgoing bunch has overflowed.
    ///
    /// # Safety
    /// `bunch` must be a live initialized `FOutBunch`.
    unsafe fn bunch_is_error(&self, bunch: *mut FOutBunch) -> Result<bool, Self::Error>;
    /// Constructs a scoped outgoing bunch for `channel`, runs `body`, then destroys it.
    ///
    /// # Safety
    /// `channel` must be a live open `UChannel` with a live connection. The bunch
    /// pointer passed to `body` is valid only inside `body` and must not escape it.
    unsafe fn with_out_bunch<F>(
        &self,
        channel: *mut UChannel,
        close: i32,
        body: F,
    ) -> Result<(), Self::Error>
    where
        F: FnOnce(*mut FOutBunch) -> Result<(), Self::Error>;
    /// Sends `bunch` on `channel` without merging.
    ///
    /// # Safety
    /// `channel` must be a live open `UChannel` with a live connection, and `bunch`
    /// a live initialized `FOutBunch` created for that channel.
    unsafe fn send_bunch(&self, channel: *mut UChannel, bunch: *mut FOutBunch) -> Result<(), Self::Error>;
    /// Flushes the connection's pending outgoing packet.
    ///
    /// # Safety
    /// `connection` must be a live `UNetConnection` with initialized packet state
    /// and a live driver.
    unsafe fn flush_net(&self, connection: *mut UNetConnection) -> Result<(), Self::Error>;
    /// Closes and frees the send-file archive.
    ///
    /// # Safety
    /// `archive` must be a live send-file archive owned by the caller; it is
    /// dangling afterwards and the channel's `SendFileAr` slot must be cleared.
    unsafe fn delete_archive(&self, archive: *mut c_void) -> Result<(), Self::Error>;
}

// The canonical Rust arena already owns GMem chunks. Keep the mark on the
// stack, including its nested typed-callback allocations, on every exit path.
struct NetworkMemScope(hp2_abi::render_span::FMemMark);
impl NetworkMemScope {
    unsafe fn new(stack: *mut FMemStack) -> Self {
        let mut mark = std::mem::MaybeUninit::uninit();
        unsafe {
            hp2_core::mem::mark_init(mark.as_mut_ptr(), stack);
            Self(mark.assume_init())
        }
    }
}
impl Drop for NetworkMemScope {
    fn drop(&mut self) {
        unsafe {
            hp2_core::mem::mark_pop(&self.0);
        }
    }
}

/// C++ operations required by the Rust `UnChan.cpp` bodies.
///
/// Pointer-returning and scalar-returning operations use out parameters so
/// their C++ thunk can report a captured exception without crossing the plain
/// C ABI.  The derived-channel callbacks are deliberately scoped to source
/// blocks whose values are opaque to generated mirrors (archives, FStrings,
/// reflection and `TMap`); their C++ definitions retain precisely the oracle
/// expressions named by the field comments.
#[repr(C)]
pub struct Hp2NetChanServices {
    /// Narrow C++ leaf adapter for chan_check_failed.
    pub chan_check_failed: unsafe extern "C" fn(*const c_char, *const c_char, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_out_num_bits.
    pub chan_conn_out_num_bits: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_out_num_bytes.
    pub chan_conn_out_num_bytes: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_last_out.
    pub chan_conn_last_out: unsafe extern "C" fn(*mut c_void, *mut *mut FOutBunch) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_last_start.
    pub chan_conn_last_start: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_last_end.
    pub chan_conn_last_end: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_last_out_bunch_get.
    pub chan_conn_last_out_bunch_get: unsafe extern "C" fn(*mut c_void, *mut *mut FOutBunch) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_last_out_bunch_set.
    pub chan_conn_last_out_bunch_set: unsafe extern "C" fn(*mut c_void, *mut FOutBunch) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_send_raw_bunch.
    pub chan_conn_send_raw_bunch: unsafe extern "C" fn(*mut c_void, *mut FOutBunch, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_is_net_ready.
    pub chan_conn_is_net_ready: unsafe extern "C" fn(*mut c_void, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_tarray_remove_channel.
    pub chan_tarray_remove_channel: unsafe extern "C" fn(*mut TArrayRaw, *mut c_void, *mut i32) -> i32,
    pub bunches: Hp2NetBunchServices,
    /// Narrow C++ leaf adapter for chan_mark_pop_last_start.
    pub chan_mark_pop_last_start: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_mark_set_last_end.
    pub chan_mark_set_last_end: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_out_bunch_is_error.
    pub chan_out_bunch_is_error: unsafe extern "C" fn(*mut FOutBunch, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_out_bunch_num_bits.
    pub chan_out_bunch_num_bits: unsafe extern "C" fn(*mut FOutBunch, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_out_bunch_num_bytes.
    pub chan_out_bunch_num_bytes: unsafe extern "C" fn(*mut FOutBunch, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_out_bunch_data.
    pub chan_out_bunch_data: unsafe extern "C" fn(*mut FOutBunch, *mut *const u8) -> i32,
    /// Narrow C++ leaf adapter for chan_out_bunch_serialize_bits.
    pub chan_out_bunch_serialize_bits: unsafe extern "C" fn(*mut FOutBunch, *const u8, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_pm_serialize_object.
    pub chan_pm_serialize_object: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_pm_serialize_name.
    pub chan_pm_serialize_name: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_virtual_received_bunch.
    pub chan_virtual_received_bunch: unsafe extern "C" fn(*mut c_void, *mut FInBunch) -> i32,
    /// Narrow C++ leaf adapter for chan_virtual_set_closing_flag.
    pub chan_virtual_set_closing_flag: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_channel_delete.
    pub chan_channel_delete: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_uobject_destroy.
    pub chan_uobject_destroy: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_object_get_flags.
    pub chan_object_get_flags: unsafe extern "C" fn(*mut c_void, *mut u32) -> i32,
    /// Narrow C++ leaf adapter for chan_object_clear_flags.
    pub chan_object_clear_flags: unsafe extern "C" fn(*mut c_void, u32) -> i32,
    /// Narrow C++ leaf adapter for chan_object_set_flags.
    pub chan_object_set_flags: unsafe extern "C" fn(*mut c_void, u32) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_conditional_destroy.
    pub chan_conn_conditional_destroy: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_driver_time_since.
    pub chan_driver_time_since: unsafe extern "C" fn(*mut c_void, *const u8, *mut f32) -> i32,
    /// Narrow C++ leaf adapter for chan_driver_notify_get_level.
    pub chan_driver_notify_get_level: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_driver_time_into.
    pub chan_driver_time_into: unsafe extern "C" fn(*mut c_void, *mut u8) -> i32,
    /// Narrow C++ leaf adapter for chan_driver_time_minus_spawn_priority.
    pub chan_driver_time_minus_spawn_priority: unsafe extern "C" fn(*mut c_void, *mut u8) -> i32,
    /// Narrow C++ leaf adapter for chan_channel_class_at.
    pub chan_channel_class_at: unsafe extern "C" fn(i32, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_in_bunch_serialize_string.
    pub chan_in_bunch_serialize_string: unsafe extern "C" fn(*mut FInBunch, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_in_bunch_is_error.
    pub chan_in_bunch_is_error: unsafe extern "C" fn(*mut FInBunch, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_notify_received_text.
    pub chan_notify_received_text: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_out_bunch_serialize_string.
    pub chan_out_bunch_serialize_string: unsafe extern "C" fn(*mut FOutBunch, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_actor_channels_remove.
    pub chan_conn_actor_channels_remove: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_array_num.
    pub chan_array_num: unsafe extern "C" fn(*const TArrayRaw, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_array_add.
    pub chan_array_add: unsafe extern "C" fn(*mut TArrayRaw, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_array_add_zeroed.
    pub chan_array_add_zeroed: unsafe extern "C" fn(*mut TArrayRaw, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_array_empty.
    pub chan_array_empty: unsafe extern "C" fn(*mut TArrayRaw, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_array_remove_item_i32.
    pub chan_array_remove_item_i32: unsafe extern "C" fn(*mut TArrayRaw, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_array_add_unique_i32.
    pub chan_array_add_unique_i32: unsafe extern "C" fn(*mut TArrayRaw, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_array_i32_at.
    pub chan_array_i32_at: unsafe extern "C" fn(*const TArrayRaw, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_array_i32_set.
    pub chan_array_i32_set: unsafe extern "C" fn(*mut TArrayRaw, i32, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_array_ptr_at.
    pub chan_array_ptr_at: unsafe extern "C" fn(*const TArrayRaw, i32, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_array_data.
    pub chan_array_data: unsafe extern "C" fn(*mut TArrayRaw, *mut *mut u8) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_get_class.
    pub chan_actor_get_class: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_flags.
    pub chan_actor_flags: unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32, *mut i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_get_roles.
    pub chan_actor_get_roles: unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_pre_net_receive.
    pub chan_actor_pre_net_receive: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_post_net_receive.
    pub chan_actor_post_net_receive: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_post_net_begin_play.
    pub chan_actor_post_net_begin_play: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_should_script_replicate.
    pub chan_actor_should_script_replicate: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_optimized_rep_list.
    pub chan_actor_optimized_rep_list: unsafe extern "C" fn(
        *mut c_void,
        *mut u8,
        *mut c_void,
        *mut i32,
        *mut c_void,
        i32,
        *mut *mut i32,
        *mut i32,
    ) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_process_event.
    pub chan_actor_process_event: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut u8) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_level_num_reps_add.
    pub chan_actor_level_num_reps_add: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_is_player_pawn.
    pub chan_actor_is_player_pawn: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_handle_client_player.
    pub chan_actor_handle_client_player: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_channels_set.
    pub chan_actor_channels_set: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_remove_sent_temporary.
    pub chan_conn_remove_sent_temporary: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_add_sent_temporary.
    pub chan_conn_add_sent_temporary: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_conn_flush_net.
    pub chan_conn_flush_net: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_driver_recording_demo.
    pub chan_driver_recording_demo: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_map_class_cache.
    pub chan_map_class_cache: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_cache_rep_condition_count.
    pub chan_cache_rep_condition_count: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_cache_max_index.
    pub chan_cache_max_index: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_cache_from_index.
    pub chan_cache_from_index: unsafe extern "C" fn(*mut c_void, i32, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_cache_from_field.
    pub chan_cache_from_field: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_cache_rep_property_at.
    pub chan_cache_rep_property_at: unsafe extern "C" fn(*mut c_void, i32, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_field_kind.
    pub chan_field_kind: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_field_name; writes the FName index (i32) to out.
    pub chan_field_name: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_object_init_properties.
    pub chan_object_init_properties: unsafe extern "C" fn(*mut u8, i32, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_class_rep_record.
    pub chan_class_rep_record: unsafe extern "C" fn(*mut c_void, i32, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_rep_record_metadata.
    pub chan_rep_record_metadata: unsafe extern "C" fn(*mut c_void, *mut *mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_property_metadata.
    pub chan_property_metadata:
        unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32, *mut i32, *mut i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_property_replicated_metadata.
    pub chan_property_replicated_metadata:
        unsafe extern "C" fn(*mut c_void, *mut *mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_property_net_serialize.
    pub chan_property_net_serialize:
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut u8, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_property_copy_single.
    pub chan_property_copy_single: unsafe extern "C" fn(*mut c_void, *mut u8, *mut u8) -> i32,
    /// Narrow C++ leaf adapter for chan_property_destroy_value.
    pub chan_property_destroy_value: unsafe extern "C" fn(*mut c_void, *mut u8) -> i32,
    /// Narrow C++ leaf adapter for chan_property_exit_recent.
    pub chan_property_exit_recent: unsafe extern "C" fn(*mut u8, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_property_identical.
    pub chan_property_identical: unsafe extern "C" fn(*mut c_void, *mut u8, *mut u8, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_property_is_object.
    pub chan_property_is_object: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_property_name_kind.
    pub chan_property_name_kind: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_property_is_bool.
    pub chan_property_is_bool: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_property_owner_class.
    pub chan_property_owner_class: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_function_metadata.
    pub chan_function_metadata: unsafe extern "C" fn(
        *mut c_void,
        *mut *mut c_void,
        *mut i32,
        *mut *mut c_void,
        *mut *mut c_void,
    ) -> i32,
    /// Narrow C++ leaf adapter for chan_function_find.
    pub chan_function_find: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_function_super.
    pub chan_function_super: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_function_param_first.
    pub chan_function_param_first: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_function_param_next.
    pub chan_function_param_next: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_frame_step_condition.
    pub chan_frame_step_condition:
        unsafe extern "C" fn(*mut c_void, *mut c_void, i32, *mut c_void, *mut u32) -> i32,
    /// Narrow C++ leaf adapter for chan_bunch_read_int.
    pub chan_bunch_read_int: unsafe extern "C" fn(*mut FInBunch, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_bunch_read_bit.
    pub chan_bunch_read_bit: unsafe extern "C" fn(*mut FInBunch, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_bunch_is_error.
    pub chan_bunch_is_error: unsafe extern "C" fn(*mut FInBunch, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_bunch_serialize_object.
    pub chan_bunch_serialize_object: unsafe extern "C" fn(*mut FInBunch, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_bunch_serialize_vector.
    pub chan_bunch_serialize_vector: unsafe extern "C" fn(*mut FInBunch, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_bunch_write_int.
    pub chan_bunch_write_int: unsafe extern "C" fn(*mut FOutBunch, i32, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_bunch_serialize_byte.
    pub chan_bunch_serialize_byte: unsafe extern "C" fn(*mut FInBunch, *mut u8) -> i32,
    /// Narrow C++ leaf adapter for chan_bunch_write_byte.
    pub chan_bunch_write_byte: unsafe extern "C" fn(*mut FOutBunch, u8) -> i32,
    /// Narrow C++ leaf adapter for chan_bunch_mark_pop.
    pub chan_bunch_mark_pop: unsafe extern "C" fn(*mut FOutBunch, i32, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_retirement_get.
    pub chan_retirement_get: unsafe extern "C" fn(*mut c_void, i32, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_retirement_in_packet.
    pub chan_retirement_in_packet: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_retirement_set_in_packet.
    pub chan_retirement_set_in_packet: unsafe extern "C" fn(*mut c_void, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_retirement_out_packet.
    pub chan_retirement_out_packet: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_retirement_set_out.
    pub chan_retirement_set_out: unsafe extern "C" fn(*mut c_void, i32, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_retirement_reliable.
    pub chan_retirement_reliable: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_retirement_set_reliable.
    pub chan_retirement_set_reliable: unsafe extern "C" fn(*mut c_void, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_object_to_index.
    pub chan_object_to_index: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_can_serialize_object.
    pub chan_can_serialize_object: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_level_destroy_actor.
    pub chan_level_destroy_actor: unsafe extern "C" fn(*mut c_void, *mut c_void, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_net_mode_client (reads Actor->Level->NetMode).
    pub chan_actor_net_mode_client: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_download_receive_data.
    pub chan_download_receive_data: unsafe extern "C" fn(*mut c_void, *const u8, i32) -> i32,
    /// Narrow C++ leaf adapter for UDownload::DownloadDone.
    pub chan_download_done: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for delete on UDownload.
    pub chan_download_delete: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_file_archive_serialize.
    pub chan_file_archive_serialize: unsafe extern "C" fn(*mut c_void, *mut u8, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_file_archive_is_error.
    pub chan_file_archive_is_error: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_file_archive_delete.
    pub chan_file_archive_delete: unsafe extern "C" fn(*mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_package_info.
    pub chan_package_info:
        unsafe extern "C" fn(*mut c_void, i32, *mut i32, *mut *mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_package_find_guid.
    pub chan_package_find_guid: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_package_remove.
    pub chan_package_remove: unsafe extern "C" fn(*mut c_void, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_file_create_reader.
    pub chan_file_create_reader: unsafe extern "C" fn(*const u32, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_notify_sending_file.
    pub chan_notify_sending_file: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_string_set_tchar.
    pub chan_string_set_tchar: unsafe extern "C" fn(*mut c_void, *const u32) -> i32,
    /// Narrow C++ leaf adapter for chan_string_append.
    pub chan_string_append: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_describe_format.
    pub chan_actor_describe_format: unsafe extern "C" fn(*mut c_void, *mut c_void, i32, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_object_is_valid.
    pub chan_object_is_valid: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_object_is_actor.
    pub chan_object_is_actor: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_object_is_class.
    pub chan_object_is_class: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_class_is_actor_subclass.
    pub chan_class_is_actor_subclass: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_player.
    pub chan_actor_player: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Address of the canonical Rust-owned GMem arena; no allocation or callback.
    pub chan_mem_stack: unsafe extern "C" fn() -> *mut FMemStack,
    /// Typed SDK NewZeroed byte/INT views of the existing Rust arena.
    pub chan_mem_new_zeroed: unsafe extern "C" fn(i32, *mut *mut u8) -> i32,
    pub chan_mem_new_int: unsafe extern "C" fn(i32, *mut *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_log_invalid_new_channel_packet.
    pub chan_log_invalid_new_channel_packet: unsafe extern "C" fn(i32, i32, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_log_invalid_actor_class.
    pub chan_log_invalid_actor_class: unsafe extern "C" fn() -> i32,
    /// Narrow C++ leaf adapter for chan_log_actor_not_spawned.
    pub chan_log_actor_not_spawned: unsafe extern "C" fn() -> i32,
    /// Narrow C++ leaf adapter for chan_recent_add.
    pub chan_recent_add: unsafe extern "C" fn(*mut TArrayRaw, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_retirement_empty.
    pub chan_retirement_empty: unsafe extern "C" fn(*mut TArrayRaw, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_retirement_add.
    pub chan_retirement_add: unsafe extern "C" fn(*mut TArrayRaw, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_mark_num_bits.
    pub chan_mark_num_bits: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_log_received_unwanted_function.
    pub chan_log_received_unwanted_function: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_log_control_overflow.
    pub chan_log_control_overflow: unsafe extern "C" fn() -> i32,
    /// Narrow C++ leaf adapter for chan_log_file_net_invalid.
    pub chan_log_file_net_invalid: unsafe extern "C" fn() -> i32,
    /// Narrow C++ leaf adapter for chan_log_file_skip.
    pub chan_log_file_skip: unsafe extern "C" fn(*const u32) -> i32,
    /// Narrow C++ leaf adapter for chan_log_file_net_send.
    pub chan_log_file_net_send: unsafe extern "C" fn(*const u32) -> i32,
    /// Narrow C++ leaf adapter for chan_in_bunch_num_bytes.
    pub chan_in_bunch_num_bytes: unsafe extern "C" fn(*mut FInBunch, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_in_bunch_data.
    pub chan_in_bunch_data: unsafe extern "C" fn(*mut FInBunch, *mut *const u8) -> i32,
    /// Narrow C++ leaf adapter for chan_in_bunch_serialize_guid.
    pub chan_in_bunch_serialize_guid: unsafe extern "C" fn(*mut FInBunch, *mut u8) -> i32,
    /// Narrow C++ leaf adapter for chan_string_equals_tchar.
    pub chan_string_equals_tchar: unsafe extern "C" fn(*mut c_void, *const u32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_package_file_info.
    pub chan_package_file_info: unsafe extern "C" fn(*mut c_void, i32, *mut i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_package_has_linker.
    pub chan_package_has_linker: unsafe extern "C" fn(*mut c_void, i32, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_file_copy_src_filename.
    pub chan_file_copy_src_filename: unsafe extern "C" fn(*mut UFileChannel, *mut c_void, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_out_bunch_serialize_bytes.
    pub chan_out_bunch_serialize_bytes: unsafe extern "C" fn(*mut FOutBunch, *mut u8, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_out_bunch_serialize_vector.
    pub chan_out_bunch_serialize_vector: unsafe extern "C" fn(*mut FOutBunch, *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_actor_level.
    pub chan_actor_level: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
    /// Narrow C++ leaf adapter for chan_player_is_viewport.
    pub chan_player_is_viewport: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    /// Narrow C++ leaf adapter for chan_mem_zero.
    pub chan_mem_zero: unsafe extern "C" fn(*mut u8, i32) -> i32,
    /// Narrow C++ leaf adapter for chan_file_size.
    pub chan_file_size: unsafe extern "C" fn(*const u32, *mut i32) -> i32,
}
const _: () = assert!(std::mem::size_of::<Hp2NetChanServices>() == 165 * std::mem::size_of::<usize>());

macro_rules! call {
    ($e:expr) => {
        if $e != 0 {
            return Err(Thrown);
        }
    };
}
macro_rules! checked {
    ($s:expr,$expr:literal,$line:expr) => {
        call!(($s.chan_check_failed)(
            concat!($expr, "\0").as_ptr().cast(),
            c"UnChan.cpp".as_ptr().cast(),
            $line
        ))
    };
}

struct NativeChannelTickOps<'a>(&'a Hp2NetChanServices);

struct NativeDescriptionOps<'a> {
    services: &'a Hp2NetChanServices,
    output: *mut c_void,
}

mod actor;
mod actor_native;
mod channel;
mod control;
mod describe;
mod file;
mod receive;
mod send;

pub(crate) use actor::{
    ActorPropertyMetadata, ActorReceiveOps, ActorReplicateOps, ActorSetActorOps, actor_received_bunch_with,
    actor_replicate_actor_with, set_actor_with,
};
pub use actor::{actor_close, actor_destroy, actor_init, actor_received_nak, actor_set_closing, actor_tick};
pub use actor_native::{actor_describe, actor_received_bunch, actor_replicate_actor, actor_set_actor};
pub(crate) use channel::CoreChannelTickOps;
pub use channel::{
    channel_close, channel_destroy, channel_init, channel_route_destroy, channel_set_closing_flag,
};
use channel::{connection_reliable_slot, slot_is};
pub(crate) use control::{ControlSendOps, control_send_with_ops};
pub use control::{
    control_describe, control_destroy, control_received_bunch, control_received_bunch_core, control_serialize,
};
pub(crate) use describe::{
    ChannelDescriptionOps, append_description_number, append_file_description, describe_actor_with,
    describe_base_with, describe_control_with, describe_file_with,
};
pub(crate) use file::{FilePackageInfo, FileReceiveOps, FileReceiveUrl};
pub use file::{
    file_describe, file_destroy, file_received_bunch, file_received_bunch_core, file_tick, file_tick_with,
};
pub(crate) use receive::{
    ChannelReceiveOps, channel_received_acks_with, channel_received_nak_with, channel_received_raw_with,
};
pub use receive::{
    channel_assert_in_sequenced, channel_describe, channel_received_acks, channel_received_nak,
    channel_received_raw, channel_received_sequenced, channel_tick, channel_tick_core, channel_tick_with,
};
pub(crate) use send::channel_send_bunch_core;
pub use send::{
    channel_is_known_type, channel_is_net_ready, channel_is_net_ready_core, channel_is_net_ready_with,
    channel_max_send_bytes, channel_max_send_bytes_core, channel_max_send_bytes_with, channel_send_bunch,
};
