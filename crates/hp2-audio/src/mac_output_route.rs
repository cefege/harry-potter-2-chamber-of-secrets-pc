//! CoreAudio's ordered speaker map for the selected default output device.

use std::ffi::c_void;

use crate::mixer::{Speaker, SpeakerLayout};

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioFormatGetPropertyInfo(
        property: u32,
        specifier_size: u32,
        specifier: *const c_void,
        size: *mut u32,
    ) -> i32;
    fn AudioFormatGetProperty(
        property: u32,
        specifier_size: u32,
        specifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
}

/// Gets the output stream's speaker order rather than guessing from its count.
pub(crate) fn layout(channels: usize) -> Result<SpeakerLayout, String> {
    if channels == 1 {
        return SpeakerLayout::new(&[Speaker::Mono]).ok_or_else(|| "invalid mono output layout".to_owned());
    }
    if channels == 2 {
        return SpeakerLayout::new(&[Speaker::FrontLeft, Speaker::FrontRight])
            .ok_or_else(|| "invalid stereo output layout".to_owned());
    }

    let default =
        Address { selector: u32::from_be_bytes(*b"dOut"), scope: u32::from_be_bytes(*b"glob"), element: 0 };
    let mut device = 0_u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: CoreAudio writes one UInt32 device ID to the supplied aligned storage.
    let status = unsafe {
        AudioObjectGetPropertyData(
            1,
            &default,
            0,
            std::ptr::null(),
            &mut size,
            (&mut device as *mut u32).cast(),
        )
    };
    if status != 0 || size != 4 || device == 0 {
        return Err(format!("cannot identify CoreAudio default output device ({status})"));
    }

    let address =
        Address { selector: u32::from_be_bytes(*b"srnd"), scope: u32::from_be_bytes(*b"outp"), element: 0 };
    let mut bytes = 0_u32;
    // SAFETY: the device ID and property address came from CoreAudio.
    let status = unsafe { AudioObjectGetPropertyDataSize(device, &address, 0, std::ptr::null(), &mut bytes) };
    if status != 0 || bytes < 12 || !bytes.is_multiple_of(4) {
        return Err(format!("cannot query CoreAudio output channel layout ({status})"));
    }
    let mut raw = vec![0_u32; bytes as usize / 4];
    // SAFETY: raw is aligned and contains exactly the requested number of bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(device, &address, 0, std::ptr::null(), &mut bytes, raw.as_mut_ptr().cast())
    };
    if status != 0 || bytes as usize > raw.len() * 4 || bytes < 12 {
        return Err(format!("cannot read CoreAudio output channel layout ({status})"));
    }
    raw.truncate(bytes as usize / 4);

    // Expand predefined tags and bitmaps to explicit ordered descriptions.
    let tag = raw[0];
    if tag != 0 {
        let (property, specifier) = if tag == (1 << 16) {
            (u32::from_be_bytes(*b"cmpb"), raw[1])
        } else {
            (u32::from_be_bytes(*b"cmpl"), tag)
        };
        let mut expanded_bytes = 0_u32;
        // SAFETY: AudioFormat expects a pointer to one UInt32 tag or bitmap.
        let status = unsafe {
            AudioFormatGetPropertyInfo(property, 4, (&specifier as *const u32).cast(), &mut expanded_bytes)
        };
        if status != 0 || expanded_bytes < 12 || !expanded_bytes.is_multiple_of(4) {
            return Err(format!("cannot expand CoreAudio output layout ({status})"));
        }
        let mut expanded = vec![0_u32; expanded_bytes as usize / 4];
        // SAFETY: expanded is aligned and large enough for AudioFormat's declared result.
        let status = unsafe {
            AudioFormatGetProperty(
                property,
                4,
                (&specifier as *const u32).cast(),
                &mut expanded_bytes,
                expanded.as_mut_ptr().cast(),
            )
        };
        if status != 0 || expanded_bytes as usize > expanded.len() * 4 || expanded_bytes < 12 {
            return Err(format!("cannot expand CoreAudio output layout ({status})"));
        }
        expanded.truncate(expanded_bytes as usize / 4);
        raw = expanded;
    }
    let count = raw[2] as usize;
    if raw[0] != 0 || count != channels || count > (raw.len() - 3) / 5 {
        return Err(format!("CoreAudio speaker layout does not match {channels} output channels"));
    }
    let mut speakers = Vec::with_capacity(count);
    for index in 0..count {
        let label = raw[3 + index * 5];
        let speaker = match label {
            1 => Speaker::FrontLeft,
            2 => Speaker::FrontRight,
            3 => Speaker::FrontCenter,
            4 => Speaker::Lfe,
            5 | 10 => Speaker::SideLeft,
            6 | 11 => Speaker::SideRight,
            7 => Speaker::FrontLeftCenter,
            8 => Speaker::FrontRightCenter,
            9 | 44 => Speaker::RearCenter,
            33 => Speaker::RearLeft,
            34 => Speaker::RearRight,
            42 => Speaker::Mono,
            _ => return Err(format!("unsupported CoreAudio speaker label {label}")),
        };
        speakers.push(speaker);
    }
    SpeakerLayout::new(&speakers).ok_or_else(|| "invalid CoreAudio speaker layout".to_owned())
}
