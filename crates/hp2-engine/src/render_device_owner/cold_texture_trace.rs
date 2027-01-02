//! `HP2_COLD_TEXTURE_TRACE` timing of first-use texture uploads.

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Stats {
    frame: u32,
    conversions: u32,
    bytes: usize,
    elapsed: Duration,
}
thread_local! { static STATS: RefCell<Stats> = RefCell::new(Stats::default()); }
static ENABLED: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var_os("HP2_COLD_RENDER_TRACE").is_some());
static INPUT_FRAME: std::sync::LazyLock<Option<u32>> = std::sync::LazyLock::new(|| {
    std::env::var_os("HP2_TEXTURE_TRACE")?;
    std::env::var("HP2_TEXTURE_TRACE_INPUT_FRAME").ok()?.parse().ok()
});

pub(super) fn input_metadata(
    cache_id: u64,
    width: i32,
    height: i32,
    u_clamp: i32,
    v_clamp: i32,
    bytes_per_pixel: usize,
) {
    if INPUT_FRAME.is_none() {
        return;
    }
    STATS.with_borrow(|s| {
        if s.frame.checked_sub(1) == *INPUT_FRAME {
            eprintln!(
                "<HP2_TEXTURE_SOURCE> frame={} cache_id={:#x} size={}x{} clamp={}x{} stride_bytes={}",
                s.frame - 1,
                cache_id,
                width,
                height,
                u_clamp,
                v_clamp,
                width as usize * bytes_per_pixel
            );
        }
    });
}

pub(super) fn begin_frame() {
    if !*ENABLED && INPUT_FRAME.is_none() {
        return;
    }
    STATS.with_borrow_mut(|s| {
        if *ENABLED && (1..=128).contains(&s.frame) {
            eprintln!(
                "<HP2_COLD_TEXTURE> frame={} conversions={} source_bytes={} conversion_us={}",
                s.frame - 1,
                s.conversions,
                s.bytes,
                s.elapsed.as_micros()
            );
        }
        let frame = s.frame.saturating_add(1);
        *s = Stats { frame, ..Stats::default() };
    });
}
pub(super) fn start() -> Option<Instant> {
    if !*ENABLED {
        return None;
    }
    STATS.with_borrow(|s| (1..=128).contains(&s.frame).then(Instant::now))
}
pub(super) fn record(start: Option<Instant>, bytes: usize) {
    if let Some(start) = start {
        STATS.with_borrow_mut(|s| {
            s.conversions += 1;
            s.bytes += bytes;
            s.elapsed += start.elapsed();
        });
    }
}
