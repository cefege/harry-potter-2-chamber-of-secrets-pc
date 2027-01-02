//! `UFileChannel`: received bunches, package URLs, `Tick`, `Destroy` and description.

use super::*;

/// Borrowed package URL text; the package-map entry owns the FString storage.
#[derive(Clone, Copy)]
pub(crate) struct FileReceiveUrl {
    header: *mut c_void,
    data: *const u32,
    units: usize,
}

impl FileReceiveUrl {
    /// # Safety
    /// `header` is a live FString header that remains stable through one receive operation.
    pub(crate) unsafe fn from_header(header: *mut c_void) -> Option<Self> {
        if header.is_null() {
            return None;
        }
        unsafe {
            let array = header.cast::<TArrayRaw>();
            let num = (*array).num;
            let max = (*array).max;
            if num < 0 || max < num || (num > 0 && (*array).data.is_null()) {
                return None;
            }
            Some(Self { header, data: (*array).data.cast(), units: num as usize })
        }
    }
    pub(crate) fn header(self) -> *mut c_void {
        self.header
    }
    /// # Safety
    /// The package-map FString backing this view must remain live and unchanged.
    pub(crate) unsafe fn as_slice<'a>(self) -> &'a [u32] {
        if self.units == 0 { &[] } else { unsafe { std::slice::from_raw_parts(self.data, self.units) } }
    }
    /// # Safety
    /// The package-map FString backing this view must remain live and readable.
    pub(crate) unsafe fn is_empty(self) -> bool {
        let units = unsafe { self.as_slice() };
        units.first().copied().unwrap_or(0) == 0
    }
}

pub(crate) struct FilePackageInfo {
    pub(crate) url: FileReceiveUrl,
    pub(crate) guid: [u32; 4],
}

/// Operations adapting native and Core file-channel receive services.
pub(crate) trait FileReceiveOps {
    type Error;
    unsafe fn check_fail(
        &mut self,
        expression: &'static std::ffi::CStr,
        line: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn read_bunch_skip(&mut self, bunch: *mut FInBunch) -> Result<(bool, bool), Self::Error>;
    unsafe fn read_bunch_guid(&mut self, bunch: *mut FInBunch) -> Result<([u32; 4], bool), Self::Error>;
    unsafe fn bunch_data(&mut self, bunch: *mut FInBunch) -> Result<(*const u8, i32), Self::Error>;
    unsafe fn receive_download_data(
        &mut self,
        download: *mut UDownload,
        data: *const u8,
        bytes: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn log_file_invalid(&mut self) -> Result<(), Self::Error>;
    unsafe fn send_close_reply(&mut self, channel: *mut UChannel) -> Result<(), Self::Error>;
    unsafe fn package_count(&mut self, connection: *mut UNetConnection) -> Result<i32, Self::Error>;
    unsafe fn package_info(
        &mut self,
        connection: *mut UNetConnection,
        index: i32,
    ) -> Result<FilePackageInfo, Self::Error>;
    unsafe fn package_has_linker(
        &mut self,
        connection: *mut UNetConnection,
        index: i32,
    ) -> Result<bool, Self::Error>;
    unsafe fn remove_package(
        &mut self,
        connection: *mut UNetConnection,
        index: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn set_source_filename(
        &mut self,
        channel: *mut UFileChannel,
        url: FileReceiveUrl,
        index: i32,
    ) -> Result<(), Self::Error>;
    unsafe fn notify_sending_file(
        &mut self,
        connection: *mut UNetConnection,
        guid: &[u32; 4],
    ) -> Result<bool, Self::Error>;
    unsafe fn file_size(&mut self, url: FileReceiveUrl) -> Result<i32, Self::Error>;
    unsafe fn create_file_reader(&mut self, channel: *mut UFileChannel) -> Result<(), Self::Error>;
    unsafe fn log_file_skip(&mut self, channel: *mut UFileChannel) -> Result<(), Self::Error>;
    unsafe fn log_file_send(&mut self, channel: *mut UFileChannel) -> Result<(), Self::Error>;
    unsafe fn download_allowed(&mut self, connection: *mut UNetConnection) -> Result<bool, Self::Error>;
    unsafe fn sending_file(&mut self, channel: *mut UFileChannel) -> bool;
}

/// Shared `UFileChannel::ReceivedBunch` protocol and sequencing.
///
/// # Safety
/// `channel` and `bunch` must be live and the channel must retain its connection state.
pub(crate) unsafe fn file_received_bunch_with<O: FileReceiveOps>(
    ops: &mut O,
    channel: *mut UFileChannel,
    bunch: *mut FInBunch,
) -> Result<(), O::Error> {
    unsafe {
        let base = channel.cast::<UChannel>();
        if (*base).closing != 0 {
            ops.check_fail(c"!Closing", 1014)?;
        }
        let connection = (*base).connection.cast::<UNetConnection>();
        let driver = (*connection).driver.cast::<UNetDriver>();
        if (*base).opened_locally != 0 {
            let (data, bytes) = ops.bunch_data(bunch)?;
            ops.receive_download_data((*channel).download.cast(), data, bytes)?;
            return Ok(());
        }
        if !ops.download_allowed(connection)? {
            ops.log_file_invalid()?;
            return ops.send_close_reply(base);
        }
        if ops.sending_file(channel) {
            let (archive_error, is_skip) = ops.read_bunch_skip(bunch)?;
            if !archive_error && is_skip {
                ops.log_file_skip(channel)?;
                ops.remove_package(connection, (*channel.cast::<UFileChannel>()).package_index)?;
                return Ok(());
            }
        } else {
            let (guid, archive_error) = ops.read_bunch_guid(bunch)?;
            if !archive_error {
                for index in 0..ops.package_count(connection)? {
                    let info = ops.package_info(connection, index)?;
                    if info.guid != guid || info.url.is_empty() {
                        continue;
                    }
                    let max_size = (*driver).max_download_size;
                    if max_size > 0 && ops.file_size(info.url)? > max_size {
                        break;
                    }
                    ops.set_source_filename(channel, info.url, index)?;
                    if !ops.notify_sending_file(connection, &guid)? {
                        continue;
                    }
                    if !ops.package_has_linker(connection, index)? {
                        ops.check_fail(c"Info.Linker", 1078)?;
                    }
                    ops.create_file_reader(channel)?;
                    if ops.sending_file(channel) {
                        ops.log_file_send(channel)?;
                        (*channel.cast::<UFileChannel>()).package_index = index;
                        return Ok(());
                    }
                }
            }
        }
        ops.log_file_invalid()?;
        ops.send_close_reply(base)?;
    }
    Ok(())
}

struct NativeFileReceiveOps<'a>(&'a Hp2NetChanServices);

impl FileReceiveOps for NativeFileReceiveOps<'_> {
    type Error = Thrown;

    unsafe fn check_fail(&mut self, expression: &'static std::ffi::CStr, line: i32) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_check_failed)(expression.as_ptr(), c"UnChan.cpp".as_ptr(), line));
        }
        Ok(())
    }
    unsafe fn read_bunch_skip(&mut self, bunch: *mut FInBunch) -> Result<(bool, bool), Thrown> {
        static SKIP: [u32; 5] = [83, 75, 73, 80, 0];
        unsafe {
            net_bunch::with_string(|text| {
                call!((self.0.chan_in_bunch_serialize_string)(bunch, text));
                let mut error = 0;
                call!((self.0.chan_in_bunch_is_error)(bunch, &mut error));
                let mut is_skip = 0;
                if error == 0 {
                    call!((self.0.chan_string_equals_tchar)(text, SKIP.as_ptr(), &mut is_skip));
                }
                Ok((error != 0, is_skip != 0))
            })
        }
    }
    unsafe fn read_bunch_guid(&mut self, bunch: *mut FInBunch) -> Result<([u32; 4], bool), Thrown> {
        let mut guid = [0; 4];
        let mut error = 0;
        unsafe {
            call!((self.0.chan_in_bunch_serialize_guid)(bunch, guid.as_mut_ptr().cast()));
            call!((self.0.chan_in_bunch_is_error)(bunch, &mut error));
        }
        Ok((guid, error != 0))
    }
    unsafe fn bunch_data(&mut self, bunch: *mut FInBunch) -> Result<(*const u8, i32), Thrown> {
        let mut bytes = 0;
        let mut data = std::ptr::null();
        unsafe {
            call!((self.0.chan_in_bunch_num_bytes)(bunch, &mut bytes));
            call!((self.0.chan_in_bunch_data)(bunch, &mut data));
        }
        Ok((data, bytes))
    }
    unsafe fn receive_download_data(
        &mut self,
        download: *mut UDownload,
        data: *const u8,
        bytes: i32,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_download_receive_data)(download.cast(), data, bytes));
        }
        Ok(())
    }
    unsafe fn log_file_invalid(&mut self) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_log_file_net_invalid)());
        }
        Ok(())
    }
    unsafe fn send_close_reply(&mut self, channel: *mut UChannel) -> Result<(), Thrown> {
        unsafe {
            net_bunch::with_out(&self.0.bunches, channel, 1, |reply| {
                let _ = channel_send_bunch(self.0, channel, reply, 0)?;
                Ok(())
            })
        }
    }
    unsafe fn package_count(&mut self, connection: *mut UNetConnection) -> Result<i32, Thrown> {
        Ok(unsafe { (*(*connection).package_map.cast::<UPackageMap>()).list.num })
    }
    unsafe fn package_info(
        &mut self,
        connection: *mut UNetConnection,
        index: i32,
    ) -> Result<FilePackageInfo, Thrown> {
        let mut size = 0;
        let mut url = std::ptr::null_mut();
        let mut guid = [0; 4];
        unsafe {
            call!((self.0.chan_package_info)(
                (*connection).package_map,
                index,
                &mut size,
                &mut url,
                guid.as_mut_ptr().cast(),
            ));
            let url = FileReceiveUrl::from_header(url).ok_or(Thrown)?;
            Ok(FilePackageInfo { url, guid })
        }
    }
    unsafe fn package_has_linker(
        &mut self,
        connection: *mut UNetConnection,
        index: i32,
    ) -> Result<bool, Thrown> {
        let mut has_linker = 0;
        unsafe {
            call!((self.0.chan_package_has_linker)((*connection).package_map, index, &mut has_linker,));
        }
        Ok(has_linker != 0)
    }
    unsafe fn remove_package(&mut self, connection: *mut UNetConnection, index: i32) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_package_remove)((*connection).package_map, index));
        }
        Ok(())
    }
    unsafe fn set_source_filename(
        &mut self,
        channel: *mut UFileChannel,
        url: FileReceiveUrl,
        index: i32,
    ) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_file_copy_src_filename)(channel.cast(), url.header(), index));
        }
        Ok(())
    }
    unsafe fn notify_sending_file(
        &mut self,
        connection: *mut UNetConnection,
        guid: &[u32; 4],
    ) -> Result<bool, Thrown> {
        let mut notify = 0;
        unsafe {
            call!((self.0.chan_notify_sending_file)(
                connection.cast(),
                guid.as_ptr().cast_mut().cast(),
                &mut notify
            ));
        }
        Ok(notify != 0)
    }
    unsafe fn file_size(&mut self, url: FileReceiveUrl) -> Result<i32, Thrown> {
        let mut size = 0;
        unsafe {
            call!((self.0.chan_file_size)(url.header().cast::<u32>(), &mut size));
        }
        Ok(size)
    }
    unsafe fn create_file_reader(&mut self, channel: *mut UFileChannel) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_file_create_reader)(
                (*channel).src_filename.as_ptr(),
                &mut (*channel).send_file_ar,
            ));
        }
        Ok(())
    }
    unsafe fn log_file_skip(&mut self, channel: *mut UFileChannel) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_log_file_skip)((*channel).src_filename.as_ptr()));
        }
        Ok(())
    }
    unsafe fn log_file_send(&mut self, channel: *mut UFileChannel) -> Result<(), Thrown> {
        unsafe {
            call!((self.0.chan_log_file_net_send)((*channel).src_filename.as_ptr()));
        }
        Ok(())
    }
    unsafe fn download_allowed(&mut self, connection: *mut UNetConnection) -> Result<bool, Thrown> {
        Ok(unsafe { (*(*connection).driver.cast::<UNetDriver>()).allow_downloads != 0 })
    }
    unsafe fn sending_file(&mut self, channel: *mut UFileChannel) -> bool {
        unsafe { !(*channel).send_file_ar.is_null() }
    }
}

/// Native adapter for the shared `UFileChannel::ReceivedBunch` policy.
///
/// # Safety
/// `ch` and `bunch` must be live and `s` must be the initialized native service table.
pub unsafe fn file_received_bunch(
    s: &Hp2NetChanServices,
    ch: *mut UFileChannel,
    bunch: *mut FInBunch,
) -> Result<(), Thrown> {
    unsafe { file_received_bunch_with(&mut NativeFileReceiveOps(s), ch, bunch) }
}
/// Core-owned counterpart to `file_received_bunch`; no native service table is used.
///
/// # Safety
/// `channel` and `bunch` must be live and the bunch must retain its packet reader.
pub unsafe fn file_received_bunch_core(
    access: hp2_core::core_access::CoreAccess<'_>,
    channel: *mut UFileChannel,
    bunch: *mut FInBunch,
) -> hp2_core::core_access::RuntimeResult<()> {
    let mut ops = crate::file_channel_owner::CoreFileReceiveOps::new(access);
    unsafe { file_received_bunch_with(&mut ops, channel, bunch) }
}

/// Shared `UFileChannel::Tick` algorithm. File storage and packet/channel
/// operations are supplied by each owner; the scheduling and bunch sequence
/// remain one policy body.
///
/// # Safety
/// `channel`, its connection and send archive are live for the duration.
pub unsafe fn file_tick_with<O: FileTickOps>(
    channel: *mut UFileChannel,
    lan_play: i32,
    ops: &O,
) -> Result<(), O::Error> {
    unsafe {
        let base = channel.cast::<UChannel>();
        channel_tick_with(base, ops)?;
        let connection = (*base).connection.cast::<UNetConnection>();
        (*connection).time_sensitive = 1;
        let mut buffer = Vec::new();
        while (*base).opened_locally == 0 && !(*channel).send_file_ar.is_null() {
            if channel_is_net_ready_with(base, lan_play, ops)? == 0 {
                break;
            }
            let mut size = channel_max_send_bytes_with(base, ops)?;
            if size == 0 {
                break;
            }
            let file_size = ops.package_file_size(connection, (*channel).package_index)?;
            let remaining = file_size - (*channel).sent_data;
            ops.with_out_bunch(base, (size >= remaining) as i32, |bunch| {
                if size > remaining {
                    size = remaining;
                }
                buffer.resize(size as usize, 0);
                ops.archive_serialize((*channel).send_file_ar, buffer.as_mut_ptr(), size)?;
                ops.bunch_serialize_bytes(bunch, buffer.as_mut_ptr(), size)?;
                let _ = ops.archive_is_error((*channel).send_file_ar)?;
                (*channel).sent_data += size;
                (*bunch).b_reliable = 1;
                if ops.bunch_is_error(bunch)? {
                    ops.check_failed(c"!Bunch.IsError()", 1134)?;
                }
                ops.send_bunch(base, bunch)?;
                ops.flush_net(connection)?;
                if (*bunch).b_close != 0 {
                    ops.delete_archive((*channel).send_file_ar)?;
                    (*channel).send_file_ar = ptr::null_mut();
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}

struct NativeFileTickOps<'a>(&'a Hp2NetChanServices);

impl ChannelTickOps for NativeFileTickOps<'_> {
    type Error = Thrown;

    unsafe fn check_failed(&self, expression: &std::ffi::CStr, line: i32) -> Result<(), Self::Error> {
        unsafe { NativeChannelTickOps(self.0).check_failed(expression, line) }
    }
    unsafe fn driver_time_since(&self, driver: *mut UNetDriver, time: *const u8) -> Result<f32, Self::Error> {
        unsafe { NativeChannelTickOps(self.0).driver_time_since(driver, time) }
    }
    unsafe fn send_raw_bunch(
        &self,
        connection: *mut UNetConnection,
        bunch: *mut FOutBunch,
    ) -> Result<(), Self::Error> {
        unsafe { NativeChannelTickOps(self.0).send_raw_bunch(connection, bunch) }
    }
    unsafe fn connection_is_net_ready(
        &self,
        connection: *mut UNetConnection,
        saturate: i32,
    ) -> Result<i32, Self::Error> {
        unsafe { NativeChannelTickOps(self.0).connection_is_net_ready(connection, saturate) }
    }
    unsafe fn connection_out_num_bits(&self, connection: *mut UNetConnection) -> Result<i32, Self::Error> {
        unsafe { NativeChannelTickOps(self.0).connection_out_num_bits(connection) }
    }
}

impl FileTickOps for NativeFileTickOps<'_> {
    unsafe fn package_file_size(
        &self,
        connection: *mut UNetConnection,
        package_index: i32,
    ) -> Result<i32, Self::Error> {
        unsafe {
            let mut file_size = 0;
            let mut unused = 0;
            call!((self.0.chan_package_file_info)(
                (*connection).package_map,
                package_index,
                &mut file_size,
                &mut unused,
            ));
            Ok(file_size)
        }
    }

    unsafe fn archive_serialize(
        &self,
        archive: *mut c_void,
        data: *mut u8,
        count: i32,
    ) -> Result<(), Self::Error> {
        unsafe {
            call!((self.0.chan_file_archive_serialize)(archive, data, count));
            Ok(())
        }
    }

    unsafe fn archive_is_error(&self, archive: *mut c_void) -> Result<bool, Self::Error> {
        unsafe {
            let mut is_error = 0;
            call!((self.0.chan_file_archive_is_error)(archive, &mut is_error));
            Ok(is_error != 0)
        }
    }

    unsafe fn bunch_serialize_bytes(
        &self,
        bunch: *mut FOutBunch,
        data: *mut u8,
        count: i32,
    ) -> Result<(), Self::Error> {
        unsafe {
            call!((self.0.chan_out_bunch_serialize_bytes)(bunch, data, count));
            Ok(())
        }
    }

    unsafe fn bunch_is_error(&self, bunch: *mut FOutBunch) -> Result<bool, Self::Error> {
        unsafe {
            let mut is_error = 0;
            call!((self.0.chan_out_bunch_is_error)(bunch, &mut is_error));
            Ok(is_error != 0)
        }
    }

    unsafe fn with_out_bunch<F>(&self, channel: *mut UChannel, close: i32, body: F) -> Result<(), Self::Error>
    where
        F: FnOnce(*mut FOutBunch) -> Result<(), Self::Error>,
    {
        unsafe { net_bunch::with_out(&self.0.bunches, channel, close, body) }
    }

    unsafe fn send_bunch(&self, channel: *mut UChannel, bunch: *mut FOutBunch) -> Result<(), Self::Error> {
        unsafe { channel_send_bunch(self.0, channel, bunch, 0).map(|_| ()) }
    }

    unsafe fn flush_net(&self, connection: *mut UNetConnection) -> Result<(), Self::Error> {
        unsafe {
            call!((self.0.chan_conn_flush_net)(connection.cast()));
            Ok(())
        }
    }

    unsafe fn delete_archive(&self, archive: *mut c_void) -> Result<(), Self::Error> {
        unsafe {
            call!((self.0.chan_file_archive_delete)(archive));
            Ok(())
        }
    }
}

/// Native adapter for the shared `UFileChannel::Tick` algorithm.
///
/// # Safety
/// Pointer arguments and the initialized services table are live.
pub unsafe fn file_tick(
    services: &Hp2NetChanServices,
    channel: *mut UFileChannel,
    lan_play: i32,
) -> Result<(), Thrown> {
    unsafe { file_tick_with(channel, lan_play, &NativeFileTickOps(services)) }
}

///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn file_destroy(s: &Hp2NetChanServices, ch: *mut UFileChannel) -> Result<(), Thrown> {
    unsafe {
        let base = ch.cast::<UChannel>();
        if (*base).connection.is_null() {
            checked!(s, "Connection", 1149);
        }
        if channel_route_destroy(s, base)? != 0 {
            return Ok(());
        }
        if !slot_is(base) {
            checked!(s, "Connection->Channels[ChIndex]==this", 1152);
        }
        if !(*ch).send_file_ar.is_null() {
            call!((s.chan_file_archive_delete)((*ch).send_file_ar));
            (*ch).send_file_ar = std::ptr::null_mut();
        }
        if (*base).opened_locally != 0 && !(*ch).download.is_null() {
            call!((s.chan_download_done)((*ch).download));
            call!((s.chan_download_delete)((*ch).download));
            (*ch).download = std::ptr::null_mut();
        }
        channel_destroy(s, base)?;
        Ok(())
    }
}
///
/// # Safety
/// Pointer arguments must be valid for the accesses the C++ original performs, and any
/// `s` must be the initialized `GHp2NetChanServices`. Null is undefined behavior, as in C++.
pub unsafe fn file_describe(
    s: &Hp2NetChanServices,
    ch: *mut UFileChannel,
    out: *mut c_void,
) -> Result<(), Thrown> {
    unsafe { describe_file_with(&mut NativeDescriptionOps { services: s, output: out }, ch) }
}
