//! Tick-driven offline rendering for deterministic verification.
//!
//! Verification owns the same mixer signal used by physical output and samples
//! it on the game thread. It never substitutes a synthetic source-state model.

use std::cell::RefCell;
use std::sync::{LazyLock, Mutex};

use crate::mixer::MixerSignal;

/// Process-start environment variable selecting deterministic verification.
pub const ENV: &str = "HP2_DETERMINISTIC_VERIFICATION";

const RENDER_CHUNK_FRAMES: usize = 1024;

static ENABLED: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os(ENV).is_some_and(|value| value.to_str() == Some("1")));
static SECONDS: Mutex<f64> = Mutex::new(0.0);

struct Offline {
    signal: MixerSignal,
    sample_rate: u32,
    frame_fraction: f64,
}

thread_local! {
    static OFFLINE: RefCell<Option<Offline>> = const { RefCell::new(None) };
}

/// Whether this process was started in deterministic verification mode.
pub fn enabled() -> bool {
    *ENABLED
}

/// Tick-driven clock, or `None` outside deterministic verification mode.
pub fn seconds() -> Option<f64> {
    enabled().then(|| *SECONDS.lock().unwrap_or_else(|error| error.into_inner()))
}

/// Tick clock at the visual timestamp boundary, with a one-time witness.
pub fn visual_seconds() -> Option<f64> {
    let seconds = seconds()?;
    static ANNOUNCED: std::sync::Once = std::sync::Once::new();
    ANNOUNCED.call_once(|| eprintln!("<HP2_VERIFY> visuals=tick"));
    Some(seconds)
}

/// Installs the actual mixer on the thread that advances verification ticks.
pub(crate) fn install(signal: MixerSignal, sample_rate: u32) -> Result<(), String> {
    if !enabled() {
        return Err("offline audio requires deterministic verification mode".to_owned());
    }
    if sample_rate == 0 {
        return Err("offline audio sample rate must be nonzero".to_owned());
    }
    OFFLINE.with(|slot| {
        let mut slot = slot.try_borrow_mut().map_err(|_| "offline audio is already in use".to_owned())?;
        if slot.is_some() {
            return Err("offline audio mixer is already installed".to_owned());
        }
        *slot = Some(Offline { signal, sample_rate, frame_fraction: 0.0 });
        eprintln!("<HP2_VERIFY> audio=rust-mixer rate={sample_rate} channels=2");
        Ok(())
    })
}

/// Removes the mixer during subsystem teardown, on its installation thread.
pub(crate) fn uninstall() -> Result<(), String> {
    OFFLINE.with(|slot| {
        let mut slot = slot.try_borrow_mut().map_err(|_| "offline audio is already in use".to_owned())?;
        if slot.take().is_none() {
            return Err("offline audio mixer is not installed".to_owned());
        }
        Ok(())
    })
}

/// Advances the clock and renders the corresponding frames through the real mixer.
///
/// In ordinary gameplay this is inert. Missing offline initialization, invalid
/// tick deltas and recursive stepping are reported rather than silently falling
/// back to a physical device or an unrendered clock.
pub fn advance(delta_seconds: f32) -> Result<(), String> {
    if !enabled() {
        return Ok(());
    }
    if !delta_seconds.is_finite() || delta_seconds < 0.0 {
        return Err(format!(
            "deterministic verification tick delta must be finite and nonnegative, got {delta_seconds}"
        ));
    }
    OFFLINE.with(|slot| {
        let mut slot = slot.try_borrow_mut().map_err(|_| "recursive offline audio rendering".to_owned())?;
        let offline =
            slot.as_mut().ok_or_else(|| "deterministic verification audio has no mixer".to_owned())?;
        *SECONDS.lock().unwrap_or_else(|error| error.into_inner()) += f64::from(delta_seconds);
        offline.frame_fraction += f64::from(delta_seconds) * f64::from(offline.sample_rate);
        let frames = offline.frame_fraction.floor();
        offline.frame_fraction -= frames;
        let mut remaining = frames as u64;
        let mut scratch = [[0.0_f32; 2]; RENDER_CHUNK_FRAMES];
        while remaining != 0 {
            let count = remaining.min(RENDER_CHUNK_FRAMES as u64) as usize;
            oddio::run(&mut offline.signal, offline.sample_rate, &mut scratch[..count]);
            remaining -= count as u64;
        }
        Ok(())
    })
}
