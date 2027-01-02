//! `UControlChannel`: destroy, received bunches, serialization and description.

use super::*;

/// `UControlChannel::Destroy`: honor RouteDestroy before the base teardown.
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn control_destroy(s: &Hp2NetChanServices, ch: *mut c_void) -> Result<(), Thrown> {
    unsafe {
        if channel_route_destroy(s, ch.cast())? == 0 {
            channel_destroy(s, ch.cast())?;
        }
        Ok(())
    }
}

/// Shared `UControlChannel::ReceivedBunch` text loop.
pub(crate) trait ControlReceiveOps {
    type Error;
    unsafe fn check_fail(
        &mut self,
        expression: &'static std::ffi::CStr,
        line: i32,
    ) -> Result<(), Self::Error>;
    /// Reads one text record, notifies it when valid, and returns true on archive error.
    unsafe fn receive_text(
        &mut self,
        channel: *mut UChannel,
        bunch: *mut FInBunch,
    ) -> Result<bool, Self::Error>;
}

/// `UControlChannel::ReceivedBunch`: deserialize and notify until archive error.
///
/// # Safety
/// `channel` and `bunch` must be live and the bunch must retain its packet reader.
pub(crate) unsafe fn control_received_bunch_with<O: ControlReceiveOps>(
    ops: &mut O,
    channel: *mut UChannel,
    bunch: *mut FInBunch,
) -> Result<(), O::Error> {
    unsafe {
        if (*channel).closing != 0 {
            ops.check_fail(c"!Closing", 481)?;
        }
        while !ops.receive_text(channel, bunch)? {}
    }
    Ok(())
}

struct NativeControlReceiveOps<'a>(&'a Hp2NetChanServices);

impl ControlReceiveOps for NativeControlReceiveOps<'_> {
    type Error = Thrown;

    unsafe fn check_fail(&mut self, expression: &'static std::ffi::CStr, line: i32) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_check_failed)(expression.as_ptr(), c"UnChan.cpp".as_ptr(), line,));
        }
        Ok(())
    }
    unsafe fn receive_text(&mut self, channel: *mut UChannel, bunch: *mut FInBunch) -> Result<bool, Thrown> {
        let services = self.0;
        unsafe {
            net_bunch::with_string(|text| {
                call!((services.chan_in_bunch_serialize_string)(bunch, text));
                let mut error = 0;
                call!((services.chan_in_bunch_is_error)(bunch, &mut error));
                if error != 0 {
                    return Ok(true);
                }
                call!((services.chan_notify_received_text)((*channel).connection, text));
                Ok(false)
            })
        }
    }
}

/// `UControlChannel::ReceivedBunch`: dispatches each text message in the bunch.
///
/// # Safety
/// `ch` must point to a live, non-closing `UControlChannel` whose connection is
/// live, and `bunch` must be a live initialized `FInBunch` not otherwise borrowed.
/// `s` must be the initialized `GHp2NetChanServices`.
pub unsafe fn control_received_bunch(
    s: &Hp2NetChanServices,
    ch: *mut c_void,
    bunch: *mut FInBunch,
) -> Result<(), Thrown> {
    unsafe { control_received_bunch_with(&mut NativeControlReceiveOps(s), ch.cast(), bunch) }
}
struct CoreControlReceiveOps<'a> {
    access: hp2_core::core_access::CoreAccess<'a>,
}

impl ControlReceiveOps for CoreControlReceiveOps<'_> {
    type Error = hp2_core::core_access::RuntimeError;

    unsafe fn check_fail(
        &mut self,
        expression: &'static std::ffi::CStr,
        line: i32,
    ) -> hp2_core::core_access::RuntimeResult<()> {
        Err(hp2_core::core_access::RuntimeError::new(&format!(
            "ControlChannel invariant failed at UnChan.cpp:{line}: {}",
            expression.to_string_lossy()
        )))
    }
    unsafe fn receive_text(
        &mut self,
        channel: *mut UChannel,
        bunch: *mut FInBunch,
    ) -> hp2_core::core_access::RuntimeResult<bool> {
        let mut text = Vec::new();
        let decoded = unsafe {
            crate::actor_channel_owner::with_core_bunch_archive(self.access, bunch, |archive| {
                archive.serialize_fstring(&mut text)
            })
        };
        if unsafe { (*bunch).base.ar_is_error != 0 } {
            return Ok(true);
        }
        decoded?;
        text.push(0);
        unsafe {
            let connection = (*channel).connection.cast::<UNetConnection>();
            crate::level_net_owner::notify_received_text_for_driver(
                self.access,
                (*connection).driver,
                connection,
                text.as_ptr(),
            )?;
        }
        Ok(false)
    }
}

/// Core-owned counterpart to `control_received_bunch`; no native service table is used.
///
/// # Safety
/// `channel` and `bunch` must be live and the bunch must retain its packet reader.
pub unsafe fn control_received_bunch_core(
    access: hp2_core::core_access::CoreAccess<'_>,
    channel: *mut UChannel,
    bunch: *mut FInBunch,
) -> hp2_core::core_access::RuntimeResult<()> {
    unsafe { control_received_bunch_with(&mut CoreControlReceiveOps { access }, channel, bunch) }
}

/// Operations that adapt native or Core-owned control text serialization.
pub(crate) trait ControlSendOps {
    type Error;

    unsafe fn serialize_text(&self, bunch: *mut FOutBunch, text: *const u32) -> Result<(), Self::Error>;
    unsafe fn bunch_is_error(&self, bunch: *mut FOutBunch) -> Result<bool, Self::Error>;
    fn log_overflow(&self) -> Result<(), Self::Error>;
    unsafe fn send(&self, channel: *mut UChannel, bunch: *mut FOutBunch) -> Result<(), Self::Error>;
}

pub(crate) unsafe fn control_send_with_ops<O: ControlSendOps>(
    ops: &O,
    channel: *mut UChannel,
    bunch: *mut FOutBunch,
    text: *const u32,
) -> Result<(), O::Error> {
    unsafe {
        (*bunch).b_reliable = 1;
        ops.serialize_text(bunch, text)?;
        if ops.bunch_is_error(bunch)? { ops.log_overflow() } else { ops.send(channel, bunch) }
    }
}
/// `UControlChannel::SendText`: serialize, overflow-log, or reliably send one message.
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn control_serialize(
    s: &Hp2NetChanServices,
    ch: *mut c_void,
    data: *const u32,
    _msg: i32,
) -> Result<(), Thrown> {
    unsafe {
        net_bunch::with_out(&s.bunches, ch.cast(), 0, |bunch| {
            control_send_with_ops(&NativeControlSendOps(s), ch.cast(), bunch, data)
        })
    }
}

struct NativeControlSendOps<'a>(&'a Hp2NetChanServices);

impl ControlSendOps for NativeControlSendOps<'_> {
    type Error = Thrown;

    unsafe fn serialize_text(&self, bunch: *mut FOutBunch, text: *const u32) -> Result<(), Thrown> {
        unsafe {
            net_bunch::with_string(|string| {
                net_bunch::assign_string(string, text)?;
                call!((self.0.chan_out_bunch_serialize_string)(bunch, string));
                Ok(())
            })
        }
    }

    unsafe fn bunch_is_error(&self, bunch: *mut FOutBunch) -> Result<bool, Thrown> {
        unsafe {
            let mut error = 0;
            call!((self.0.chan_out_bunch_is_error)(bunch, &mut error));
            Ok(error != 0)
        }
    }

    fn log_overflow(&self) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_log_control_overflow)());
        }
        Ok(())
    }

    unsafe fn send(&self, channel: *mut UChannel, bunch: *mut FOutBunch) -> Result<(), Thrown> {
        unsafe { channel_send_bunch(self.0, channel, bunch, 1).map(|_| ()) }
    }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn control_describe(
    s: &Hp2NetChanServices,
    ch: *mut c_void,
    out: *mut c_void,
) -> Result<(), Thrown> {
    unsafe { describe_control_with(&mut NativeDescriptionOps { services: s, output: out }, ch.cast()) }
}
