//! Startup graphics settings: reading, tolerating and applying the persisted
//! `[WgpuDrv.WgpuRenderDevice]` values.

use super::*;

#[cfg(feature = "renderer-wgpu")]
pub(super) fn fallback_apply<T: Copy + PartialEq>(
    requested: T,
    fallback: T,
    mut apply: impl FnMut(T) -> Result<(), String>,
) -> Result<(T, Option<String>), String> {
    match apply(requested) {
        Ok(()) => Ok((requested, None)),
        Err(error) if requested != fallback => {
            apply(fallback).map_err(|rollback| {
                format!("requested setting failed: {error}; fallback failed: {rollback}")
            })?;
            Ok((fallback, Some(error)))
        }
        Err(error) => Err(error),
    }
}

#[cfg(feature = "renderer-wgpu")]
fn graphics_bool(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Some(true),
        "false" | "off" | "no" | "0" => Some(false),
        _ => None,
    }
}

#[cfg(feature = "renderer-wgpu")]
#[cfg(test)]
pub(super) fn parse_startup_graphics(
    default: StartupGraphics,
    aa: Option<&str>,
    samples: Option<&str>,
    anisotropy: Option<&str>,
    vsync: Option<&str>,
) -> RuntimeResult<StartupGraphics> {
    let enabled = match aa {
        Some(v) => graphics_bool(v).ok_or_else(|| RuntimeError::new("Invalid persisted UseAA"))?,
        None => default.msaa != 0,
    };
    let msaa = if enabled {
        let value = match samples {
            Some(v) => {
                v.trim().parse::<i32>().map_err(|_| RuntimeError::new("Invalid persisted NumAASamples"))?
            }
            None => {
                if default.msaa == 0 {
                    4
                } else {
                    default.msaa
                }
            }
        };
        if ![2, 4].contains(&value) {
            return Err(RuntimeError::new("Invalid persisted NumAASamples"));
        }
        value
    } else {
        0
    };
    let anisotropy = if let Some(value) = anisotropy {
        let value =
            value.trim().parse::<f64>().map_err(|_| RuntimeError::new("Invalid persisted MaxAnisotropy"))?;
        // Legacy Game.ini files can contain 2, even though the current live
        // control only offers off/4/8/16. Keep the request for fallback reporting.
        if !value.is_finite() || value.fract() != 0.0 || ![0.0, 2.0, 4.0, 8.0, 16.0].contains(&value) {
            return Err(RuntimeError::new("Invalid persisted MaxAnisotropy"));
        }
        value as u16
    } else {
        default.anisotropy
    };
    if ![0, 2, 4, 8, 16].contains(&anisotropy) {
        return Err(RuntimeError::new("Invalid persisted MaxAnisotropy"));
    }
    let vsync = match vsync {
        Some(v) if v.trim().eq_ignore_ascii_case("adaptive") || v.trim() == "2" => 2,
        Some(v) => u8::from(graphics_bool(v).ok_or_else(|| RuntimeError::new("Invalid persisted UseVSync"))?),
        None => default.vsync,
    };
    if vsync > 2 {
        return Err(RuntimeError::new("Invalid persisted UseVSync"));
    }
    Ok(StartupGraphics { msaa, anisotropy, vsync })
}

#[cfg(feature = "renderer-wgpu")]
pub(super) unsafe fn apply_startup_scene(
    renderer: &mut hp2_wgpu::RenderLoop,
    created: &hp2_wgpu::CreatedDevice,
    device: *mut UWgpuRenderDevice,
    graphics: StartupGraphics,
) -> RuntimeResult<(Option<String>, Option<String>)> {
    let old_anisotropy = renderer.anisotropy_live();
    let (anisotropy, anisotropy_warning) =
        fallback_apply(graphics.anisotropy, 0, |value| renderer.set_anisotropy_live(created, value))
            .map_err(|error| {
                RuntimeError::new(&format!("Cannot apply persisted anisotropy or fallback: {error}"))
            })?;
    let (msaa, msaa_warning) = match fallback_apply(graphics.msaa, 0, |value| {
        renderer.set_msaa(created, value)
    }) {
        Ok(value) => value,
        Err(error) => {
            if let Err(rollback) = renderer.restore_anisotropy_live(created, old_anisotropy) {
                return Err(RuntimeError::new(&format!(
                    "Cannot apply persisted MSAA or fallback: {error}; anisotropy rollback failed: {rollback}"
                )));
            }
            return Err(RuntimeError::new(&format!("Cannot apply persisted MSAA or fallback: {error}")));
        }
    };
    unsafe {
        let aa = ptr::addr_of!((*device).use_aa).read_unaligned();
        ptr::addr_of_mut!((*device).use_aa).write_unaligned((aa & !1) | i32::from(msaa != 0));
        ptr::addr_of_mut!((*device).num_aa_samples).write_unaligned(msaa);
        ptr::addr_of_mut!((*device).max_anisotropy).write_unaligned(f32::from(anisotropy));
    }
    Ok((anisotropy_warning, msaa_warning))
}

/// Interpret stale configuration without modifying it or preventing startup.
#[cfg(feature = "renderer-wgpu")]
pub(super) fn tolerant_startup_graphics(
    default: StartupGraphics,
    aa: Option<&str>,
    samples: Option<&str>,
    anisotropy: Option<&str>,
    vsync: Option<&str>,
) -> (StartupGraphics, StartupWarnings) {
    let mut warnings = StartupWarnings::default();
    let enabled = match aa {
        Some(text) => graphics_bool(text).unwrap_or_else(|| {
            warnings.msaa = Some(format!("invalid UseAA {text:?}; using off"));
            false
        }),
        None => default.msaa != 0,
    };
    let msaa = if enabled {
        let value =
            samples.and_then(|text| text.trim().parse::<i32>().ok()).unwrap_or(if samples.is_some() {
                -1
            } else if default.msaa == 0 {
                4
            } else {
                default.msaa
            });
        if [2, 4].contains(&value) {
            value
        } else {
            warnings.msaa = Some(format!("invalid NumAASamples {:?}; using off", samples));
            0
        }
    } else {
        if let Some(text) = samples
            && !matches!(text.trim().parse::<i32>(), Ok(0 | 2 | 4))
        {
            warnings.msaa.get_or_insert_with(|| format!("invalid NumAASamples {text:?}; AA remains off"));
        }
        0
    };
    let anisotropy = match anisotropy {
        Some(text) => match text.trim().parse::<f32>() {
            Ok(value) if value.is_finite() => {
                let clamp = hp2_wgpu::texture::anisotropy_clamp(value);
                let effective = if clamp == 1 { 0 } else { clamp };
                if value != f32::from(effective) {
                    warnings.anisotropy = Some(format!("legacy MaxAnisotropy {text:?} maps to {effective}"));
                }
                effective
            }
            _ => {
                warnings.anisotropy = Some(format!("invalid MaxAnisotropy {text:?}; using off"));
                0
            }
        },
        None if default.anisotropy <= 16 => default.anisotropy,
        None => {
            warnings.anisotropy = Some("invalid default MaxAnisotropy; using off".into());
            0
        }
    };
    let vsync = match vsync {
        Some(text) if text.trim().eq_ignore_ascii_case("adaptive") || text.trim() == "2" => 2,
        Some(text) => match graphics_bool(text) {
            Some(value) => u8::from(value),
            None => {
                warnings.vsync = Some(format!("invalid UseVSync {text:?}; using FIFO"));
                1
            }
        },
        None if default.vsync <= 2 => default.vsync,
        None => {
            warnings.vsync = Some("invalid default UseVSync; using FIFO".into());
            1
        }
    };
    (StartupGraphics { msaa, anisotropy, vsync }, warnings)
}

#[cfg(feature = "renderer-wgpu")]
pub(super) fn read_startup_graphics(
    access: CoreAccess<'_>,
    default: StartupGraphics,
) -> RuntimeResult<(StartupGraphics, StartupWarnings)> {
    let section: Vec<u32> = "WgpuDrv.WgpuRenderDevice".chars().map(u32::from).collect();
    let read = |key: &str| -> RuntimeResult<Option<String>> {
        let key: Vec<u32> = key.chars().map(u32::from).collect();
        Ok(access.config_get_units_from(None, &section, &key)?.map(|units| {
            units
                .into_iter()
                .map(|unit| char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }))
    };
    let aa = read("UseAA")?;
    let samples = read("NumAASamples")?;
    let anisotropy = read("MaxAnisotropy")?;
    let vsync = read("UseVSync")?;
    Ok(tolerant_startup_graphics(
        default,
        aa.as_deref(),
        samples.as_deref(),
        anisotropy.as_deref(),
        vsync.as_deref(),
    ))
}

/// Convert the reflected render-scale factor without accepting malformed values.
#[cfg(feature = "renderer-wgpu")]
pub(super) fn persisted_world_scale_percent(value: f32) -> RuntimeResult<u8> {
    let percent = value * 100.0;
    if !percent.is_finite() || !(1.0..=200.0).contains(&percent) || (percent - percent.round()).abs() > 0.001
    {
        return Err(RuntimeError::new("Invalid persisted world render scale"));
    }
    Ok(percent.round() as u8)
}
