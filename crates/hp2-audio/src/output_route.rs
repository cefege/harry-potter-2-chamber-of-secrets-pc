//! Headphone rendering selection at device initialization.
//!
//! `HP2_AUDIO_HRTF=on` and `off` explicitly select binaural or speaker output.
//! `auto` (the default) uses native route information when available and
//! defaults to speakers when the route cannot identify headphones.

/// Select whether mono spatial voices use binaural rendering.
pub(crate) fn hrtf_enabled() -> Result<bool, String> {
    match override_setting()? {
        Some(enabled) => Ok(enabled),
        None => automatic(),
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn hrtf_for_route(headphones: Option<bool>) -> Result<bool, String> {
    match override_setting()? {
        Some(enabled) => Ok(enabled),
        None => Ok(headphones.unwrap_or_else(|| {
            eprintln!("Audio: output route cannot identify headphones; auto uses speakers (set HP2_AUDIO_HRTF=on for headphones)");
            false
        })),
    }
}

fn override_setting() -> Result<Option<bool>, String> {
    match std::env::var("HP2_AUDIO_HRTF") {
        Ok(value) if value.eq_ignore_ascii_case("on") => Ok(Some(true)),
        Ok(value) if value.eq_ignore_ascii_case("off") => Ok(Some(false)),
        Ok(value) if value.eq_ignore_ascii_case("auto") => Ok(None),
        Ok(value) => Err(format!("invalid HP2_AUDIO_HRTF value {value:?}; expected auto, on or off")),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err("HP2_AUDIO_HRTF is not Unicode; expected auto, on or off".to_owned()),
    }
}

#[cfg(target_os = "macos")]
fn automatic() -> Result<bool, String> {
    use std::ffi::c_void;

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyData(
            object: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            data_size: *mut u32,
            data: *mut c_void,
        ) -> i32;
    }

    fn property(object: u32, selector: u32, scope: u32) -> Option<u32> {
        let address = Address { selector, scope, element: 0 };
        let mut size = std::mem::size_of::<u32>() as u32;
        let mut value = 0_u32;
        // SAFETY: the address and output storage use CoreAudio's documented
        // property ABI, and both queried properties have a UInt32 value.
        let status = unsafe {
            AudioObjectGetPropertyData(object, &address, 0, std::ptr::null(), &mut size, (&mut value as *mut u32).cast())
        };
        (status == 0 && size == std::mem::size_of::<u32>() as u32).then_some(value)
    }

    let Some(device) = property(1, u32::from_be_bytes(*b"dOut"), u32::from_be_bytes(*b"glob")) else {
        return Ok(false);
    };
    Ok(property(device, u32::from_be_bytes(*b"ssrc"), u32::from_be_bytes(*b"outp"))
        == Some(u32::from_be_bytes(*b"hdpn")))
}

#[cfg(target_os = "linux")]
fn automatic() -> Result<bool, String> {
    Err("Linux headphone detection requires the selected PulseAudio sink".to_owned())
}

#[cfg(windows)]
fn automatic() -> Result<bool, String> {
    // CPAL's WASAPI backend does not expose the endpoint form factor.
    Ok(false)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn automatic() -> Result<bool, String> {
    Err("automatic headphone detection is unsupported on this platform; set HP2_AUDIO_HRTF=on or off".to_owned())
}
