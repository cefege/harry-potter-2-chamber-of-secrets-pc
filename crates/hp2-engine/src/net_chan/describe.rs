//! Channel `Describe` text for base, control, actor and file channels.

use super::*;

pub(crate) trait ChannelDescriptionOps {
    type Error;
    fn set_text(&mut self, text: &[u32]) -> Result<(), Self::Error>;
    fn append_text(&mut self, text: &[u32]) -> Result<(), Self::Error>;
    unsafe fn set_actor_prefix(&mut self, actor: *mut AActor) -> Result<(), Self::Error>;
    unsafe fn package_file_size(
        &mut self,
        connection: *mut UNetConnection,
        index: i32,
    ) -> Result<i32, Self::Error>;
    unsafe fn set_file_prefix(
        &mut self,
        filename: *const u32,
        receiving: bool,
        transferred: i32,
        size: i32,
    ) -> Result<(), Self::Error>;
}

impl ChannelDescriptionOps for NativeDescriptionOps<'_> {
    type Error = Thrown;
    fn set_text(&mut self, text: &[u32]) -> Result<(), Thrown> {
        unsafe {
            call!((self.services.chan_string_set_tchar)(self.output, text.as_ptr()));
        }
        Ok(())
    }
    fn append_text(&mut self, text: &[u32]) -> Result<(), Thrown> {
        unsafe {
            net_bunch::with_string(|temporary| {
                {
                    call!((self.services.chan_string_set_tchar)(temporary, text.as_ptr()));
                    call!((self.services.chan_string_append)(self.output, temporary));
                }
                Ok(())
            })
        }
    }
    unsafe fn set_actor_prefix(&mut self, actor: *mut AActor) -> Result<(), Thrown> {
        let mut role = 0;
        let mut remote_role = 0;
        unsafe {
            call!((self.services.chan_actor_get_roles)(actor.cast(), &mut role, &mut remote_role));
            call!((self.services.chan_actor_describe_format)(self.output, actor.cast(), role, remote_role));
        }
        Ok(())
    }
    unsafe fn package_file_size(
        &mut self,
        connection: *mut UNetConnection,
        index: i32,
    ) -> Result<i32, Thrown> {
        let mut size = 0;
        let mut flags = 0;
        unsafe {
            call!((self.services.chan_package_file_info)(
                (*connection).package_map,
                index,
                &mut size,
                &mut flags
            ));
        }
        Ok(size)
    }
    unsafe fn set_file_prefix(
        &mut self,
        filename: *const u32,
        receiving: bool,
        transferred: i32,
        size: i32,
    ) -> Result<(), Thrown> {
        let mut text = Vec::new();
        unsafe {
            append_file_description(&mut text, filename, receiving, transferred, size);
        }
        text.push(0);
        self.set_text(&text)
    }
}

fn description_state(channel: *mut UChannel) -> &'static [u32] {
    static OPEN: [u32; 12] = [83, 116, 97, 116, 101, 61, 111, 112, 101, 110, 0, 0];
    static CLOSING: [u32; 15] = [83, 116, 97, 116, 101, 61, 99, 108, 111, 115, 105, 110, 103, 0, 0];
    if unsafe { (*channel).closing != 0 } { &CLOSING } else { &OPEN }
}

/// # Safety
/// Channel and output backend are live.
pub(crate) unsafe fn describe_base_with<O: ChannelDescriptionOps>(
    ops: &mut O,
    channel: *mut UChannel,
) -> Result<(), O::Error> {
    ops.set_text(description_state(channel))
}

/// # Safety
/// Channel and output backend are live.
pub(crate) unsafe fn describe_control_with<O: ChannelDescriptionOps>(
    ops: &mut O,
    channel: *mut UChannel,
) -> Result<(), O::Error> {
    ops.set_text(&[84, 101, 120, 116, 32, 0])?;
    ops.append_text(description_state(channel))
}

/// # Safety
/// Channel, its Actor when present, and output backend are live.
pub(crate) unsafe fn describe_actor_with<O: ChannelDescriptionOps>(
    ops: &mut O,
    channel: *mut UActorChannel,
) -> Result<(), O::Error> {
    let actor = unsafe { (*channel).actor.cast::<AActor>() };
    if unsafe { (*channel.cast::<UChannel>()).closing != 0 } || actor.is_null() {
        ops.set_text(&[65, 99, 116, 111, 114, 61, 78, 111, 110, 101, 32, 0])?;
    } else {
        unsafe {
            ops.set_actor_prefix(actor)?;
        }
    }
    ops.append_text(description_state(channel.cast()))
}

pub(crate) fn append_description_number(output: &mut Vec<u32>, value: i32) {
    if value < 0 {
        output.push(u32::from(b'-'));
    }
    let mut number = value.unsigned_abs();
    let mut digits = [0; 10];
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = u32::from(b'0') + number % 10;
        number /= 10;
        if number == 0 {
            break;
        }
    }
    output.extend_from_slice(&digits[start..]);
}

/// Appends the source file-channel prefix without allocating another text buffer.
///
/// # Safety
/// A non-null filename is readable through its first NUL.
pub(crate) unsafe fn append_file_description(
    output: &mut Vec<u32>,
    filename: *const u32,
    receiving: bool,
    transferred: i32,
    size: i32,
) {
    let filename = if filename.is_null() {
        &[][..]
    } else {
        let mut count = 0;
        unsafe {
            while *filename.add(count) != 0 {
                count += 1;
            }
            std::slice::from_raw_parts(filename, count)
        }
    };
    output.reserve(filename.len() + 53);
    output.extend(b"File='".iter().copied().map(u32::from));
    output.extend_from_slice(filename);
    output.extend(b"', ".iter().copied().map(u32::from));
    let status = if receiving { &b"Received="[..] } else { &b"Sent="[..] };
    output.extend(status.iter().copied().map(u32::from));
    append_description_number(output, transferred);
    output.push(u32::from(b'/'));
    append_description_number(output, size);
    output.push(u32::from(b' '));
}

/// # Safety
/// Channel, connection, package entry and download when present are live.
pub(crate) unsafe fn describe_file_with<O: ChannelDescriptionOps>(
    ops: &mut O,
    channel: *mut UFileChannel,
) -> Result<(), O::Error> {
    unsafe {
        let base = channel.cast::<UChannel>();
        let connection = (*base).connection.cast::<UNetConnection>();
        let size = ops.package_file_size(connection, (*channel).package_index)?;
        let receiving = (*base).opened_locally != 0;
        let download = (*channel).download.cast::<UDownload>();
        let filename = if receiving {
            if download.is_null() { ptr::null() } else { (*download).temp_filename.as_ptr() }
        } else {
            (*channel).src_filename.as_ptr()
        };
        let transferred = if receiving {
            if download.is_null() { 0 } else { (*download).transfered }
        } else {
            (*channel).sent_data
        };
        ops.set_file_prefix(filename, receiving, transferred, size)?;
        ops.append_text(description_state(base))
    }
}
