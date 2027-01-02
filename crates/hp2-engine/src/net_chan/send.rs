//! `UChannel::SendBunch`, send-size and readiness checks, and known channel types.

use super::*;

trait SendBunchOps {
    type Error;

    unsafe fn channel_registered(&self, channel: *mut UChannel) -> bool;
    unsafe fn check(&self, expression: &'static [u8], line: i32) -> Result<(), Self::Error>;
    unsafe fn bunch_is_error(&self, bunch: *mut FOutBunch) -> Result<bool, Self::Error>;
    unsafe fn out_stats(
        &self,
        connection: *mut UNetConnection,
    ) -> Result<(i32, i32, *mut c_void), Self::Error>;
    unsafe fn last_out(&self, connection: *mut UNetConnection) -> Result<*mut FOutBunch, Self::Error>;
    unsafe fn bunch_num_bytes(&self, bunch: *mut FOutBunch) -> Result<i32, Self::Error>;
    unsafe fn append_to_last(&self, last: *mut FOutBunch, bunch: *mut FOutBunch) -> Result<(), Self::Error>;
    unsafe fn last_out_bunch(&self, connection: *mut UNetConnection) -> Result<*mut FOutBunch, Self::Error>;
    unsafe fn pop_last_start(
        &self,
        connection: *mut UNetConnection,
        end: *mut c_void,
    ) -> Result<(), Self::Error>;
    unsafe fn copy_out(&self, bunch: *mut FOutBunch) -> Result<*mut FOutBunch, Self::Error>;
    unsafe fn assign_out(
        &self,
        destination: *mut FOutBunch,
        source: *mut FOutBunch,
    ) -> Result<(), Self::Error>;
    unsafe fn set_last_out_bunch(
        &self,
        connection: *mut UNetConnection,
        bunch: *mut FOutBunch,
    ) -> Result<(), Self::Error>;
    unsafe fn send_raw(
        &self,
        connection: *mut UNetConnection,
        bunch: *mut FOutBunch,
    ) -> Result<i32, Self::Error>;
    unsafe fn set_closing(&self, channel: *mut UChannel) -> Result<(), Self::Error>;
    unsafe fn set_last_end(&self, connection: *mut UNetConnection) -> Result<(), Self::Error>;
}

unsafe fn send_bunch_with_ops<O: SendBunchOps>(
    ops: &O,
    channel: *mut UChannel,
    mut bunch: *mut FOutBunch,
    mut merge: i32,
) -> Result<i32, O::Error> {
    unsafe {
        if (*channel).closing != 0 {
            ops.check(b"!Closing\0", 303)?;
        }
        if !ops.channel_registered(channel) {
            ops.check(b"Connection->Channels[ChIndex]==this\0", 304)?;
        }
        if ops.bunch_is_error(bunch)? {
            ops.check(b"!Bunch->IsError()\0", 305)?;
        }
        let connection = (*channel).connection.cast::<UNetConnection>();
        if (*channel).open_packet_id == crate::prim::INDEX_NONE && (*channel).opened_locally != 0 {
            (*bunch).b_open = 1;
            (*channel).open_temporary = i32::from((*bunch).b_reliable == 0);
        }
        if (*channel).open_temporary != 0 && (*bunch).b_reliable != 0 {
            ops.check(b"!Bunch->bReliable\0", 316)?;
        }
        let mut out_bunch = ptr::null_mut();
        let (bits, bytes, end) = ops.out_stats(connection)?;
        if merge != 0 && (*connection).allow_merge != 0 {
            let last = ops.last_out(connection)?;
            let bunch_bytes = ops.bunch_num_bytes(bunch)?;
            if (*last).ch_index == (*bunch).ch_index
                && bits != 0
                && bytes + bunch_bytes + 9 <= (*connection).max_packet
            {
                ops.append_to_last(last, bunch)?;
                (*last).b_reliable |= (*bunch).b_reliable;
                (*last).b_open |= (*bunch).b_open;
                (*last).b_close |= (*bunch).b_close;
                out_bunch = ops.last_out_bunch(connection)?;
                bunch = last;
                ops.pop_last_start(connection, end)?;
                (*connection).out_bun_acc = (*connection).out_bun_acc.wrapping_sub(1);
                merge = 1;
            } else {
                merge = 0;
            }
        } else {
            merge = 0;
        }
        if (*bunch).b_reliable != 0 {
            if out_bunch.is_null() {
                if (*channel).num_out_rec >= 127 + (*bunch).b_close as i32 {
                    ops.check(b"NumOutRec<RELIABLE_BUFFER-1+Bunch->bClose\0", 348)?;
                }
                (*bunch).next = ptr::null_mut();
                (*connection).out_reliable[(*channel).ch_index as usize] =
                    (*connection).out_reliable[(*channel).ch_index as usize].wrapping_add(1);
                (*bunch).ch_sequence = (*connection).out_reliable[(*channel).ch_index as usize];
                (*channel).num_out_rec = (*channel).num_out_rec.wrapping_add(1);
                out_bunch = ops.copy_out(bunch)?;
                let mut tail = ptr::addr_of_mut!((*channel).out_rec);
                while !(*tail).is_null() {
                    tail = ptr::addr_of_mut!((*(*tail).cast::<FOutBunch>()).next);
                }
                *tail = out_bunch.cast();
            } else {
                (*bunch).next = (*out_bunch).next;
                ops.assign_out(out_bunch, bunch)?;
            }
            ops.set_last_out_bunch(connection, out_bunch)?;
        } else {
            out_bunch = bunch;
            ops.set_last_out_bunch(connection, ptr::null_mut())?;
        }
        (*out_bunch).received_ack = 0;
        let packet = ops.send_raw(connection, out_bunch)?;
        if (*channel).open_packet_id == crate::prim::INDEX_NONE && (*channel).opened_locally != 0 {
            (*channel).open_packet_id = packet;
        }
        if (*out_bunch).b_close != 0 {
            ops.set_closing(channel)?;
        }
        let last = ops.last_out(connection)?;
        ops.assign_out(last, out_bunch)?;
        ops.set_last_end(connection)?;
        let _ = merge;
        Ok(packet)
    }
}
/// `UChannel::SendBunch`.
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn channel_send_bunch(
    s: &Hp2NetChanServices,
    ch: *mut UChannel,
    b: *mut FOutBunch,
    merge: i32,
) -> Result<i32, Thrown> {
    unsafe { send_bunch_with_ops(&NativeSendBunchOps(s), ch, b, merge) }
}

struct NativeSendBunchOps<'a>(&'a Hp2NetChanServices);

impl SendBunchOps for NativeSendBunchOps<'_> {
    type Error = Thrown;

    unsafe fn channel_registered(&self, channel: *mut UChannel) -> bool {
        slot_is(channel)
    }

    unsafe fn check(&self, expression: &'static [u8], line: i32) -> Result<(), Thrown> {
        let status = unsafe {
            (self.0.chan_check_failed)(expression.as_ptr().cast(), c"UnChan.cpp".as_ptr().cast(), line)
        };
        if status != 0 { Err(Thrown) } else { Ok(()) }
    }

    unsafe fn bunch_is_error(&self, bunch: *mut FOutBunch) -> Result<bool, Thrown> {
        unsafe {
            let mut error = 0;
            call!((self.0.chan_out_bunch_is_error)(bunch, &mut error));
            Ok(error != 0)
        }
    }

    unsafe fn out_stats(&self, connection: *mut UNetConnection) -> Result<(i32, i32, *mut c_void), Thrown> {
        unsafe {
            let mut bits = 0;
            let mut bytes = 0;
            let mut end = ptr::null_mut();
            call!((self.0.chan_conn_out_num_bits)(connection.cast(), &mut bits));
            call!((self.0.chan_conn_out_num_bytes)(connection.cast(), &mut bytes));
            call!((self.0.chan_conn_last_end)(connection.cast(), &mut end));
            Ok((bits, bytes, end))
        }
    }

    unsafe fn last_out(&self, connection: *mut UNetConnection) -> Result<*mut FOutBunch, Thrown> {
        unsafe {
            let mut last = ptr::null_mut();
            call!((self.0.chan_conn_last_out)(connection.cast(), &mut last));
            Ok(last)
        }
    }

    unsafe fn bunch_num_bytes(&self, bunch: *mut FOutBunch) -> Result<i32, Thrown> {
        unsafe {
            let mut bytes = 0;
            call!((self.0.chan_out_bunch_num_bytes)(bunch, &mut bytes));
            Ok(bytes)
        }
    }

    unsafe fn append_to_last(&self, last: *mut FOutBunch, bunch: *mut FOutBunch) -> Result<(), Thrown> {
        unsafe {
            let mut data = ptr::null();
            let mut bits = 0;
            call!((self.0.chan_out_bunch_data)(bunch, &mut data));
            call!((self.0.chan_out_bunch_num_bits)(bunch, &mut bits));
            call!((self.0.chan_out_bunch_serialize_bits)(last, data, bits));
            Ok(())
        }
    }

    unsafe fn last_out_bunch(&self, connection: *mut UNetConnection) -> Result<*mut FOutBunch, Thrown> {
        unsafe {
            let mut bunch = ptr::null_mut();
            call!((self.0.chan_conn_last_out_bunch_get)(connection.cast(), &mut bunch));
            Ok(bunch)
        }
    }

    unsafe fn pop_last_start(&self, connection: *mut UNetConnection, end: *mut c_void) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_mark_pop_last_start)(connection.cast(), end));
            Ok(())
        }
    }

    unsafe fn copy_out(&self, bunch: *mut FOutBunch) -> Result<*mut FOutBunch, Thrown> {
        unsafe { net_bunch::copy_out(&self.0.bunches, bunch) }
    }

    unsafe fn assign_out(&self, destination: *mut FOutBunch, source: *mut FOutBunch) -> Result<(), Thrown> {
        unsafe { net_bunch::assign_out(destination, source) }
    }

    unsafe fn set_last_out_bunch(
        &self,
        connection: *mut UNetConnection,
        bunch: *mut FOutBunch,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_conn_last_out_bunch_set)(connection.cast(), bunch));
            Ok(())
        }
    }

    unsafe fn send_raw(&self, connection: *mut UNetConnection, bunch: *mut FOutBunch) -> Result<i32, Thrown> {
        unsafe {
            let mut packet = 0;
            call!((self.0.chan_conn_send_raw_bunch)(connection.cast(), bunch, 1, &mut packet));
            Ok(packet)
        }
    }

    unsafe fn set_closing(&self, channel: *mut UChannel) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_virtual_set_closing_flag)(channel.cast()));
            Ok(())
        }
    }

    unsafe fn set_last_end(&self, connection: *mut UNetConnection) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_mark_set_last_end)(connection.cast(), connection.cast()));
            Ok(())
        }
    }
}
/// Canonical Core send path for a live channel and Core-allocated bunch.
///
/// # Safety
/// Channel, connection, queues and bunch storage must remain live throughout packet encoding.
pub(crate) unsafe fn channel_send_bunch_core(
    access: hp2_core::core_access::CoreAccess<'_>,
    channel: *mut UChannel,
    bunch: *mut FOutBunch,
    merge: i32,
) -> hp2_core::core_access::RuntimeResult<i32> {
    unsafe { send_bunch_with_ops(&CoreSendBunchOps { access }, channel, bunch, merge) }
}

struct CoreSendBunchOps<'a> {
    access: hp2_core::core_access::CoreAccess<'a>,
}
impl SendBunchOps for CoreSendBunchOps<'_> {
    type Error = hp2_core::core_access::RuntimeError;

    unsafe fn channel_registered(&self, channel: *mut UChannel) -> bool {
        let connection = unsafe { (*channel).connection.cast::<UNetConnection>() };
        let index = unsafe { (*channel).ch_index };
        !connection.is_null()
            && (0..1023).contains(&index)
            && unsafe { (*connection).channels[index as usize] == channel.cast() }
    }

    unsafe fn check(&self, expression: &'static [u8], _line: i32) -> Result<(), Self::Error> {
        let expression = expression.strip_suffix(&[0]).unwrap_or(expression);
        let message = std::str::from_utf8(expression).unwrap_or("Core channel assertion failed");
        Err(hp2_core::core_access::RuntimeError::new(message))
    }

    unsafe fn bunch_is_error(&self, bunch: *mut FOutBunch) -> Result<bool, Self::Error> {
        Ok(unsafe { (*bunch).base.ar_is_error != 0 })
    }

    unsafe fn out_stats(
        &self,
        connection: *mut UNetConnection,
    ) -> Result<(i32, i32, *mut c_void), Self::Error> {
        let bits = unsafe { (*connection).out.num };
        let bytes = bits.wrapping_add(7) >> 3;
        let end = unsafe { ptr::addr_of_mut!((*connection).last_end).cast() };
        Ok((bits, bytes, end))
    }

    unsafe fn last_out(&self, connection: *mut UNetConnection) -> Result<*mut FOutBunch, Self::Error> {
        Ok(unsafe { ptr::addr_of_mut!((*connection).last_out) })
    }

    unsafe fn bunch_num_bytes(&self, bunch: *mut FOutBunch) -> Result<i32, Self::Error> {
        Ok(unsafe { (*bunch).base.num.wrapping_add(7) >> 3 })
    }

    unsafe fn append_to_last(&self, last: *mut FOutBunch, bunch: *mut FOutBunch) -> Result<(), Self::Error> {
        unsafe {
            hp2_core::bits::writer_serialize_bits(
                last.cast(),
                (*bunch).base.buffer.data.cast(),
                (*bunch).base.num,
            );
        }
        Ok(())
    }

    unsafe fn last_out_bunch(&self, connection: *mut UNetConnection) -> Result<*mut FOutBunch, Self::Error> {
        Ok(unsafe { (*connection).last_out_bunch.cast() })
    }

    unsafe fn pop_last_start(
        &self,
        connection: *mut UNetConnection,
        _end: *mut c_void,
    ) -> Result<(), Self::Error> {
        let mark = unsafe { (*connection).last_start };
        unsafe {
            hp2_core::bits::writer_mark_pop_with_checker(
                &mut (*connection).out,
                mark.overflowed,
                mark.num,
                |_, _| Err(hp2_core::core_access::RuntimeError::new("Core packet mark pop assertion")),
            )
        }
    }

    unsafe fn copy_out(&self, bunch: *mut FOutBunch) -> Result<*mut FOutBunch, Self::Error> {
        unsafe { net_bunch::copy_out_core(bunch) }
            .map_err(|_| hp2_core::core_access::RuntimeError::new("Core reliable bunch copy failed"))
    }

    unsafe fn assign_out(
        &self,
        destination: *mut FOutBunch,
        source: *mut FOutBunch,
    ) -> Result<(), Self::Error> {
        unsafe { net_bunch::assign_out_core(destination, source) }
            .map_err(|_| hp2_core::core_access::RuntimeError::new("Core bunch assignment failed"))
    }

    unsafe fn set_last_out_bunch(
        &self,
        connection: *mut UNetConnection,
        bunch: *mut FOutBunch,
    ) -> Result<(), Self::Error> {
        unsafe {
            (*connection).last_out_bunch = bunch.cast();
        }
        Ok(())
    }

    unsafe fn send_raw(
        &self,
        connection: *mut UNetConnection,
        bunch: *mut FOutBunch,
    ) -> Result<i32, Self::Error> {
        unsafe { crate::connection_owner::send_raw_bunch(self.access, connection, bunch, true) }
    }

    unsafe fn set_closing(&self, channel: *mut UChannel) -> Result<(), Self::Error> {
        unsafe {
            (*channel).closing = 1;
        }
        Ok(())
    }

    unsafe fn set_last_end(&self, connection: *mut UNetConnection) -> Result<(), Self::Error> {
        unsafe {
            (*connection).last_end.overflowed = (*connection).out.ar_is_error;
            (*connection).last_end.num = (*connection).out.num;
        }
        Ok(())
    }
}
/// `UChannel::MaxSendBytes`: leave framing headroom in the connection packet.
///
/// # Safety
/// `channel` and its connection output state are live.
pub unsafe fn channel_max_send_bytes_with<O: ChannelTickOps>(
    channel: *mut UChannel,
    ops: &O,
) -> Result<i32, O::Error> {
    unsafe {
        let connection = (*channel).connection.cast::<UNetConnection>();
        let bits = ops.connection_out_num_bits(connection)?;
        let header_bits = if bits != 0 { 0 } else { 16 };
        let max_bits = (*connection).max_packet * 8 - header_bits - bits - 65;
        Ok((max_bits / 8).max(0))
    }
}

/// Native adapter for `UChannel::MaxSendBytes`.
///
/// # Safety
/// `channel` and its connection output state are live.
pub unsafe fn channel_max_send_bytes(
    services: &Hp2NetChanServices,
    channel: *mut UChannel,
) -> Result<i32, Thrown> {
    unsafe { channel_max_send_bytes_with(channel, &NativeChannelTickOps(services)) }
}

/// Core adapter for the shared `UChannel::MaxSendBytes` policy.
///
/// # Safety
/// `channel` and its connection output state are live canonical records.
pub unsafe fn channel_max_send_bytes_core(
    access: hp2_core::core_access::CoreAccess<'_>,
    channel: *mut UChannel,
) -> hp2_core::core_access::RuntimeResult<i32> {
    unsafe { channel_max_send_bytes_with(channel, &CoreChannelTickOps::new(access)) }
}

/// `UChannel::IsNetReady`, including the source reliable-bunch saturation limit.
///
/// # Safety
/// `channel` and its connection are live.
pub unsafe fn channel_is_net_ready_with<O: ChannelTickOps>(
    channel: *mut UChannel,
    saturate: i32,
    ops: &O,
) -> Result<i32, O::Error> {
    unsafe {
        if (*channel).num_out_rec >= 127 {
            return Ok(0);
        }
        let connection = (*channel).connection.cast::<UNetConnection>();
        ops.connection_is_net_ready(connection, saturate)
    }
}

/// Native adapter for `UChannel::IsNetReady`.
///
/// # Safety
/// `channel` and its connection are live.
pub unsafe fn channel_is_net_ready(
    services: &Hp2NetChanServices,
    channel: *mut UChannel,
    saturate: i32,
) -> Result<i32, Thrown> {
    unsafe { channel_is_net_ready_with(channel, saturate, &NativeChannelTickOps(services)) }
}

/// Core adapter for `UChannel::IsNetReady`.
///
/// # Safety
/// `channel` and its connection are live canonical records.
pub unsafe fn channel_is_net_ready_core(
    access: hp2_core::core_access::CoreAccess<'_>,
    channel: *mut UChannel,
    saturate: i32,
) -> hp2_core::core_access::RuntimeResult<i32> {
    unsafe { channel_is_net_ready_with(channel, saturate, &CoreChannelTickOps::new(access)) }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn channel_is_known_type(s: &Hp2NetChanServices, ty: i32) -> Result<i32, Thrown> {
    unsafe {
        if !(0..8).contains(&ty) {
            return Ok(0);
        }
        let mut c = std::ptr::null_mut();
        call!((s.chan_channel_class_at)(ty, &mut c));
        Ok((!c.is_null()) as i32)
    }
}
