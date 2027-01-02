//! Base `UChannel` tick adapters, `Init`, closing flag, `Destroy` and `Close`.

use super::*;

impl ChannelTickOps for NativeChannelTickOps<'_> {
    type Error = Thrown;

    unsafe fn check_failed(&self, expression: &std::ffi::CStr, line: i32) -> Result<(), Self::Error> {
        unsafe {
            call!((self.0.chan_check_failed)(expression.as_ptr(), c"UnChan.cpp".as_ptr().cast(), line,));
            Ok(())
        }
    }

    unsafe fn driver_time_since(&self, driver: *mut UNetDriver, time: *const u8) -> Result<f32, Self::Error> {
        unsafe {
            let mut seconds = 0.0;
            call!((self.0.chan_driver_time_since)(driver.cast(), time, &mut seconds));
            Ok(seconds)
        }
    }

    unsafe fn send_raw_bunch(
        &self,
        connection: *mut UNetConnection,
        bunch: *mut FOutBunch,
    ) -> Result<(), Self::Error> {
        unsafe {
            let mut unused = 0;
            call!((self.0.chan_conn_send_raw_bunch)(connection.cast(), bunch, 0, &mut unused,));
            Ok(())
        }
    }

    unsafe fn connection_is_net_ready(
        &self,
        connection: *mut UNetConnection,
        saturate: i32,
    ) -> Result<i32, Self::Error> {
        unsafe {
            let mut ready = 0;
            call!((self.0.chan_conn_is_net_ready)(connection.cast(), saturate, &mut ready));
            Ok(ready)
        }
    }

    unsafe fn connection_out_num_bits(&self, connection: *mut UNetConnection) -> Result<i32, Self::Error> {
        unsafe {
            let mut bits = 0;
            call!((self.0.chan_conn_out_num_bits)(connection.cast(), &mut bits));
            Ok(bits)
        }
    }
}

pub(crate) struct CoreChannelTickOps<'a> {
    access: hp2_core::core_access::CoreAccess<'a>,
}

impl<'a> CoreChannelTickOps<'a> {
    pub(crate) fn new(access: hp2_core::core_access::CoreAccess<'a>) -> Self {
        Self { access }
    }
}

impl ChannelTickOps for CoreChannelTickOps<'_> {
    type Error = hp2_core::core_access::RuntimeError;

    unsafe fn check_failed(&self, expression: &std::ffi::CStr, line: i32) -> Result<(), Self::Error> {
        Err(hp2_core::core_access::RuntimeError::new(&format!(
            "{} (UnChan.cpp:{line})",
            expression.to_string_lossy()
        )))
    }

    unsafe fn driver_time_since(&self, driver: *mut UNetDriver, time: *const u8) -> Result<f32, Self::Error> {
        if driver.is_null() || time.is_null() {
            return Err(hp2_core::core_access::RuntimeError::new("Invalid canonical channel timer"));
        }
        let previous = unsafe { ptr::read_unaligned(time.cast::<[u8; 8]>()) };
        Ok(crate::lev_tic::ftime_sub(
            i64::from_ne_bytes(unsafe { (*driver).time }),
            i64::from_ne_bytes(previous),
        ))
    }

    unsafe fn send_raw_bunch(
        &self,
        connection: *mut UNetConnection,
        bunch: *mut FOutBunch,
    ) -> Result<(), Self::Error> {
        unsafe {
            crate::connection_owner::send_raw_bunch(self.access, connection, bunch, false)?;
        }
        Ok(())
    }

    unsafe fn connection_is_net_ready(
        &self,
        connection: *mut UNetConnection,
        saturate: i32,
    ) -> Result<i32, Self::Error> {
        unsafe { crate::connection_owner::is_net_ready(self.access, connection, saturate) }
    }

    unsafe fn connection_out_num_bits(&self, connection: *mut UNetConnection) -> Result<i32, Self::Error> {
        if connection.is_null() {
            return Err(hp2_core::core_access::RuntimeError::new("Null canonical UNetConnection"));
        }
        Ok(unsafe { hp2_core::bits::writer_get_num_bits(ptr::addr_of_mut!((*connection).out)) })
    }
}

/// `UChannel::Init`.
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn channel_init(ch: *mut UChannel, conn: *mut UNetConnection, index: i32, local: i32) {
    unsafe {
        (*ch).connection = conn.cast();
        (*ch).ch_index = index;
        (*ch).opened_locally = local;
        (*ch).open_packet_id = crate::prim::INDEX_NONE;
        (*ch).negotiated_ver = (*conn).negotiated_ver;
    }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn channel_set_closing_flag(ch: *mut UChannel) {
    unsafe {
        (*ch).closing = 1;
    }
}
unsafe fn connection_channel_slot(ch: *mut UChannel) -> *mut *mut c_void {
    unsafe {
        let conn = (*ch).connection.cast::<UNetConnection>();
        std::ptr::addr_of_mut!((*conn).channels).cast::<*mut c_void>().offset((*ch).ch_index as isize)
    }
}
pub(super) unsafe fn connection_reliable_slot(ch: *mut UChannel) -> *mut i32 {
    unsafe {
        let conn = (*ch).connection.cast::<UNetConnection>();
        std::ptr::addr_of_mut!((*conn).in_reliable).cast::<i32>().offset((*ch).ch_index as isize)
    }
}
pub(super) fn slot_is(ch: *mut UChannel) -> bool {
    unsafe { connection_channel_slot(ch).read() == ch.cast() }
}

/// `UChannel::RouteDestroy`.
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn channel_route_destroy(s: &Hp2NetChanServices, ch: *mut UChannel) -> Result<i32, Thrown> {
    unsafe {
        let c = (*ch).connection;
        if c.is_null() {
            return Ok(0);
        }
        let mut f = 0;
        call!((s.chan_object_get_flags)(c, &mut f));
        if f & 2 != 0 {
            call!((s.chan_object_clear_flags)(ch.cast(), 0x00800000));
            let mut d = 0;
            call!((s.chan_conn_conditional_destroy)(c, &mut d));
            if d != 0 {
                return Ok(1);
            }
            call!((s.chan_object_set_flags)(ch.cast(), 0x00800000));
        }
        Ok(0)
    }
}
/// `UChannel::Destroy` after a derived route-destroy check.
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn channel_destroy(s: &Hp2NetChanServices, ch: *mut UChannel) -> Result<(), Thrown> {
    unsafe {
        if (*ch).connection.is_null() {
            checked!(s, "Connection", 86);
        }
        if !slot_is(ch) {
            checked!(s, "Connection->Channels[ChIndex]==this", 87);
        }
        let mut out = (*ch).out_rec.cast::<FOutBunch>();
        let mut input = (*ch).in_rec.cast::<FInBunch>();
        (*ch).out_rec = std::ptr::null_mut();
        (*ch).in_rec = std::ptr::null_mut();
        (*ch).num_out_rec = 0;
        (*ch).num_in_rec = 0;
        let mut cleanup = Ok(());
        while !out.is_null() {
            let next = (*out).next.cast();
            let result = net_bunch::delete_out(&s.bunches, out);
            cleanup = cleanup.and(result);
            out = next;
        }
        while !input.is_null() {
            let next = (*input).next.cast();
            let result = net_bunch::delete_in(&s.bunches, input);
            cleanup = cleanup.and(result);
            input = next;
        }
        cleanup?;
        let conn = (*ch).connection.cast::<UNetConnection>();
        let mut removed = 0;
        call!((s.chan_tarray_remove_channel)(
            std::ptr::addr_of_mut!((*conn).open_channels),
            ch.cast(),
            &mut removed,
        ));
        if removed != 1 {
            checked!(s, "Connection->OpenChannels.RemoveItem(this)==1", 96);
        }
        connection_channel_slot(ch).write(std::ptr::null_mut());
        (*ch).connection = std::ptr::null_mut();
        call!((s.chan_uobject_destroy)(ch.cast()));
        Ok(())
    }
}
/// `UChannel::Close`.
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn channel_close(s: &Hp2NetChanServices, ch: *mut UChannel) -> Result<(), Thrown> {
    unsafe { channel_owner::close_with_ops(&NativeCloseOps(s), ch) }
}

struct NativeCloseOps<'a>(&'a Hp2NetChanServices);

impl CloseOps for NativeCloseOps<'_> {
    type Error = Thrown;

    unsafe fn channel_is_registered(&self, channel: *mut UChannel) -> Result<bool, Thrown> {
        Ok(slot_is(channel))
    }

    unsafe fn connection_state(&self, channel: *mut UChannel) -> Result<i32, Thrown> {
        unsafe {
            let connection = (*channel).connection.cast::<UNetConnection>();
            Ok((*connection).state)
        }
    }

    unsafe fn is_closing(&self, channel: *mut UChannel) -> bool {
        unsafe { (*channel).closing != 0 }
    }

    unsafe fn with_close_bunch<T>(
        &self,
        channel: *mut UChannel,
        body: impl FnOnce(*mut FOutBunch) -> Result<T, Thrown>,
    ) -> Result<T, Thrown> {
        unsafe { net_bunch::with_out(&self.0.bunches, channel, 1, body) }
    }

    unsafe fn bunch_is_error(&self, bunch: *mut FOutBunch) -> Result<bool, Thrown> {
        unsafe {
            let mut error = 0;
            call!((self.0.chan_out_bunch_is_error)(bunch, &mut error));
            Ok(error != 0)
        }
    }

    unsafe fn bunch_is_close(&self, bunch: *mut FOutBunch) -> bool {
        unsafe { (*bunch).b_close != 0 }
    }

    unsafe fn set_reliable(&self, bunch: *mut FOutBunch) {
        unsafe { (*bunch).b_reliable = 1 }
    }

    unsafe fn send_close_bunch(&self, channel: *mut UChannel, bunch: *mut FOutBunch) -> Result<(), Thrown> {
        unsafe { channel_send_bunch(self.0, channel, bunch, 0).map(|_| ()) }
    }

    fn invalid_channel_slot(&self) -> Result<(), Thrown> {
        unsafe {
            checked!(self.0, "Connection->Channels[ChIndex]==this", 65);
        }
        Ok(())
    }

    fn invalid_close_bunch(&self) -> Result<(), Thrown> {
        unsafe {
            checked!(self.0, "!CloseBunch.IsError()", 73);
        }
        Ok(())
    }

    fn invalid_close_flag(&self) -> Result<(), Thrown> {
        unsafe {
            checked!(self.0, "CloseBunch.bClose", 74);
        }
        Ok(())
    }
}
