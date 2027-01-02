//! `UChannel` receive path: sequenced and raw bunches, acks, naks, `Tick` and `Describe`.

use super::*;

///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
/// Operations required by the shared incoming-channel sequencing policy.
pub(crate) trait ChannelReceiveOps {
    type Error;

    unsafe fn check_fail(&self, expression: &'static std::ffi::CStr, line: i32) -> Result<(), Self::Error>;
    unsafe fn copy_in(&self, bunch: *const FInBunch) -> Result<*mut FInBunch, Self::Error>;
    unsafe fn delete_in(&self, bunch: *mut FInBunch) -> Result<(), Self::Error>;
    unsafe fn received_bunch(&self, channel: *mut UChannel, bunch: *mut FInBunch) -> Result<(), Self::Error>;
    unsafe fn delete_channel(&self, channel: *mut UChannel) -> Result<(), Self::Error>;
    unsafe fn delete_out(&self, bunch: *mut FOutBunch) -> Result<(), Self::Error>;
    unsafe fn send_raw_bunch(&self, channel: *mut UChannel, bunch: *mut FOutBunch)
    -> Result<(), Self::Error>;
}

struct NativeChannelReceiveOps<'a>(&'a Hp2NetChanServices);

impl ChannelReceiveOps for NativeChannelReceiveOps<'_> {
    type Error = Thrown;

    unsafe fn check_fail(&self, expression: &'static std::ffi::CStr, line: i32) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_check_failed)(expression.as_ptr(), c"UnChan.cpp".as_ptr(), line));
        }
        Ok(())
    }
    unsafe fn copy_in(&self, bunch: *const FInBunch) -> Result<*mut FInBunch, Thrown> {
        unsafe { net_bunch::copy_in(&self.0.bunches, bunch) }
    }
    unsafe fn delete_in(&self, bunch: *mut FInBunch) -> Result<(), Thrown> {
        unsafe { net_bunch::delete_in(&self.0.bunches, bunch) }
    }
    unsafe fn received_bunch(&self, channel: *mut UChannel, bunch: *mut FInBunch) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_virtual_received_bunch)(channel.cast(), bunch));
        }
        Ok(())
    }
    unsafe fn delete_channel(&self, channel: *mut UChannel) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_channel_delete)(channel.cast()));
        }
        Ok(())
    }
    unsafe fn delete_out(&self, bunch: *mut FOutBunch) -> Result<(), Thrown> {
        unsafe { net_bunch::delete_out(&self.0.bunches, bunch) }
    }
    unsafe fn send_raw_bunch(&self, channel: *mut UChannel, bunch: *mut FOutBunch) -> Result<(), Thrown> {
        let mut unused = 0;
        unsafe {
            call!((self.0.chan_conn_send_raw_bunch)((*channel).connection, bunch, 0, &mut unused,));
        }
        Ok(())
    }
}

/// `UChannel::ReceivedSequencedBunch`: returns nonzero when the channel was deleted.
///
/// # Safety
/// `ch` must be a live `UChannel` whose connection is live, and `bunch` a live
/// initialized `FInBunch`. When this returns nonzero `ch` has been deleted and
/// must not be used. `s` must be the initialized `GHp2NetChanServices`.
pub unsafe fn channel_received_sequenced(
    s: &Hp2NetChanServices,
    ch: *mut UChannel,
    bunch: *mut FInBunch,
) -> Result<i32, Thrown> {
    unsafe { channel_received_sequenced_with(&NativeChannelReceiveOps(s), ch, bunch).map(i32::from) }
}

pub(crate) unsafe fn channel_received_sequenced_with<O: ChannelReceiveOps>(
    ops: &O,
    ch: *mut UChannel,
    bunch: *mut FInBunch,
) -> Result<bool, O::Error> {
    unsafe {
        if (*bunch).b_reliable != 0 {
            connection_reliable_slot(ch).write((*bunch).ch_sequence);
        }
        if (*ch).closing == 0 {
            ops.received_bunch(ch, bunch)?;
        }
        if (*bunch).b_close != 0 {
            ops.delete_channel(ch)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

/// `UChannel::AssertInSequenced`: checks that queued incoming bunches are ordered.
///
/// # Safety
/// `ch` must be a live `UChannel` whose `InRec` list consists of live `FInBunch`
/// records. `s` must be the initialized `GHp2NetChanServices`.
pub unsafe fn channel_assert_in_sequenced(s: &Hp2NetChanServices, ch: *mut UChannel) -> Result<(), Thrown> {
    unsafe { channel_assert_in_sequenced_with(&NativeChannelReceiveOps(s), ch) }
}

pub(crate) unsafe fn channel_assert_in_sequenced_with<O: ChannelReceiveOps>(
    ops: &O,
    ch: *mut UChannel,
) -> Result<(), O::Error> {
    unsafe {
        let mut incoming = (*ch).in_rec.cast::<FInBunch>();
        while !incoming.is_null() && !(*incoming).next.is_null() {
            let next = (*incoming).next.cast::<FInBunch>();
            if (*next).ch_sequence <= (*incoming).ch_sequence {
                ops.check_fail(c"In->Next->ChSequence>In->ChSequence", 190)?;
            }
            incoming = next;
        }
    }
    Ok(())
}

/// `UChannel::ReceivedRawBunch`: dispatches or queues an incoming bunch.
///
/// # Safety
/// `ch` must be a live `UChannel` whose connection is live and whose `InRec` list
/// consists of live `FInBunch` records; `bunch` must be a live initialized
/// `FInBunch`. The channel may be deleted by this call. `s` must be the
/// initialized `GHp2NetChanServices`.
pub unsafe fn channel_received_raw(
    s: &Hp2NetChanServices,
    ch: *mut UChannel,
    bunch: *mut FInBunch,
) -> Result<(), Thrown> {
    unsafe { channel_received_raw_with(&NativeChannelReceiveOps(s), ch, bunch) }
}

pub(crate) unsafe fn channel_received_raw_with<O: ChannelReceiveOps>(
    ops: &O,
    ch: *mut UChannel,
    bunch: *mut FInBunch,
) -> Result<(), O::Error> {
    unsafe {
        if !slot_is(ch) {
            ops.check_fail(c"Connection->Channels[ChIndex]==this", 231)?;
        }
        let reliable = connection_reliable_slot(ch);
        if (*bunch).b_reliable != 0 && (*bunch).ch_sequence != reliable.read().wrapping_add(1) {
            if (*bunch).ch_sequence <= reliable.read() {
                ops.check_fail(c"Bunch.ChSequence > Connection->InReliable[ChIndex]", 241)?;
            }
            let mut position = std::ptr::addr_of_mut!((*ch).in_rec);
            while !(*position).is_null() {
                let queued = (*position).cast::<FInBunch>();
                if (*queued).ch_sequence == (*bunch).ch_sequence {
                    return Ok(());
                }
                if (*queued).ch_sequence > (*bunch).ch_sequence {
                    break;
                }
                position = std::ptr::addr_of_mut!((*queued).next);
            }
            let queued = ops.copy_in(bunch)?;
            (*queued).next = *position;
            *position = queued.cast();
            (*ch).num_in_rec += 1;
            if (*ch).num_in_rec > 128 {
                ops.check_fail(c"NumInRec<=RELIABLE_BUFFER", 263)?;
            }
            channel_assert_in_sequenced_with(ops, ch)?;
            return Ok(());
        }
        if channel_received_sequenced_with(ops, ch, bunch)? {
            return Ok(());
        }
        while !(*ch).in_rec.is_null() {
            let queued = (*ch).in_rec.cast::<FInBunch>();
            if (*queued).ch_sequence != reliable.read().wrapping_add(1) {
                break;
            }
            (*ch).in_rec = (*queued).next;
            (*ch).num_in_rec -= 1;
            let result = channel_received_sequenced_with(ops, ch, queued);
            let cleanup = ops.delete_in(queued);
            let deleted = result?;
            cleanup?;
            if deleted {
                return Ok(());
            }
            channel_assert_in_sequenced_with(ops, ch)?;
        }
    }
    Ok(())
}

/// `UChannel::ReceivedAcks`: retires acknowledged reliable bunches.
///
/// # Safety
/// `ch` must be a live `UChannel` whose connection is live and whose `OutRec` list
/// consists of live `FOutBunch` records; the channel may be deleted by this call,
/// so `ch` must not be used afterwards unless it is still in its connection slot.
/// `s` must be the initialized `GHp2NetChanServices`.
pub unsafe fn channel_received_acks(s: &Hp2NetChanServices, ch: *mut UChannel) -> Result<(), Thrown> {
    unsafe { channel_received_acks_with(&NativeChannelReceiveOps(s), ch) }
}

pub(crate) unsafe fn channel_received_acks_with<O: ChannelReceiveOps>(
    ops: &O,
    ch: *mut UChannel,
) -> Result<(), O::Error> {
    unsafe {
        if !slot_is(ch) {
            ops.check_fail(c"Connection->Channels[ChIndex]==this", 110)?;
        }
        let mut verify = (*ch).out_rec.cast::<FOutBunch>();
        while !verify.is_null() && !(*verify).next.is_null() {
            let next = (*verify).next.cast::<FOutBunch>();
            if (*next).ch_sequence <= (*verify).ch_sequence {
                ops.check_fail(c"Out->Next->ChSequence>Out->ChSequence", 114)?;
            }
            verify = next;
        }
        let mut close = 0;
        while !(*ch).out_rec.is_null() && (*(*ch).out_rec.cast::<FOutBunch>()).received_ack != 0 {
            let out = (*ch).out_rec.cast::<FOutBunch>();
            close |= (*out).b_close;
            (*ch).out_rec = (*out).next;
            ops.delete_out(out)?;
            (*ch).num_out_rec -= 1;
        }
        if close != 0 || ((*ch).open_temporary != 0 && (*ch).open_acked != 0) {
            if !(*ch).out_rec.is_null() {
                ops.check_fail(c"!OutRec", 130)?;
            }
            ops.delete_channel(ch)?;
        }
    }
    Ok(())
}

pub(crate) unsafe fn channel_received_nak_with<O: ChannelReceiveOps>(
    ops: &O,
    ch: *mut UChannel,
    id: i32,
) -> Result<(), O::Error> {
    unsafe {
        let mut out = (*ch).out_rec.cast::<FOutBunch>();
        while !out.is_null() {
            if (*out).packet_id == id && (*out).received_ack == 0 {
                if (*out).b_reliable == 0 {
                    ops.check_fail(c"Out->bReliable", 432)?;
                }
                ops.send_raw_bunch(ch, out)?;
            }
            out = (*out).next.cast();
        }
    }
    Ok(())
}
/// Shared `UChannel::Tick` body used by native and canonical channel owners.
///
/// # Safety
/// `channel` and its reliable resend chain are live.
pub unsafe fn channel_tick_with<O: ChannelTickOps>(channel: *mut UChannel, ops: &O) -> Result<(), O::Error> {
    unsafe {
        if (*channel).ch_index == 0 && (*channel).open_acked == 0 {
            let connection = (*channel).connection.cast::<UNetConnection>();
            let mut bunch = (*channel).out_rec.cast::<FOutBunch>();
            while !bunch.is_null() {
                if (*bunch).received_ack == 0 {
                    let elapsed = ops.driver_time_since(
                        (*connection).driver.cast::<UNetDriver>(),
                        (*bunch).time.as_ptr(),
                    )?;
                    if elapsed > 1.0 {
                        if (*bunch).b_reliable == 0 {
                            ops.check_failed(c"Out->bReliable", 172)?;
                        }
                        ops.send_raw_bunch(connection, bunch)?;
                    }
                }
                bunch = (*bunch).next.cast();
            }
        }
    }
    Ok(())
}

/// Native adapter for the shared `UChannel::Tick` body.
///
/// # Safety
/// `channel` and its reliable resend chain are live.
pub unsafe fn channel_tick(services: &Hp2NetChanServices, channel: *mut UChannel) -> Result<(), Thrown> {
    unsafe { channel_tick_with(channel, &NativeChannelTickOps(services)) }
}

/// Core adapter for the shared `UChannel::Tick` body.
///
/// # Safety
/// `channel` and its reliable resend chain are live canonical records.
pub unsafe fn channel_tick_core(
    access: hp2_core::core_access::CoreAccess<'_>,
    channel: *mut UChannel,
) -> hp2_core::core_access::RuntimeResult<()> {
    unsafe { channel_tick_with(channel, &CoreChannelTickOps::new(access)) }
}
/// `UChannel::ReceivedNak`: resends unacknowledged reliable bunches of packet `id`.
///
/// # Safety
/// `ch` must be a live `UChannel` whose `OutRec` list consists of live `FOutBunch`
/// records and whose connection is live. `s` must be the initialized `GHp2NetChanServices`.
pub unsafe fn channel_received_nak(s: &Hp2NetChanServices, ch: *mut UChannel, id: i32) -> Result<(), Thrown> {
    unsafe { channel_received_nak_with(&NativeChannelReceiveOps(s), ch, id) }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn channel_describe(
    s: &Hp2NetChanServices,
    ch: *mut UChannel,
    out: *mut c_void,
) -> Result<(), Thrown> {
    unsafe { describe_base_with(&mut NativeDescriptionOps { services: s, output: out }, ch) }
}
