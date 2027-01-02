//! `HP2_COLD_RENDER_TRACE` per-frame upload, mipmap and pipeline timing trace.

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Stats {
    frame: u32,
    start_ns: u64,
    uploads: u32,
    upload_bytes: usize,
    upload: Duration,
    mipmaps: Duration,
    pipelines: Duration,
    pipeline_count: usize,
}

thread_local! {
    static STATS: RefCell<Stats> = RefCell::new(Stats::default());
}
static ENABLED: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var_os("HP2_COLD_RENDER_TRACE").is_some());

pub(super) fn begin_frame() {
    if !*ENABLED {
        return;
    }
    let now = super::native_pacing_now_ns();
    STATS.with_borrow_mut(|s| {
        if (1..=128).contains(&s.frame) {
            eprintln!("<HP2_COLD_RENDER> frame={} start_ns={} next_start_ns={} uploads={} upload_bytes={} upload_us={} mip_us={} pipeline_us={} pipelines={}",
                s.frame - 1, s.start_ns, now, s.uploads, s.upload_bytes, s.upload.as_micros(),
                s.mipmaps.as_micros(), s.pipelines.as_micros(), s.pipeline_count);
        }
        let frame = s.frame.saturating_add(1);
        *s = Stats { frame, start_ns: now, ..Stats::default() };
    });
}

pub(super) fn start() -> Option<Instant> {
    if !*ENABLED {
        return None;
    }
    STATS.with_borrow(|s| (1..=128).contains(&s.frame).then(Instant::now))
}

pub(super) fn upload(start: Option<Instant>, bytes: usize) {
    if let Some(start) = start {
        STATS.with_borrow_mut(|s| {
            s.uploads += 1;
            s.upload_bytes += bytes;
            s.upload += start.elapsed();
        });
    }
}

pub(super) fn mipmaps(start: Option<Instant>) {
    if let Some(start) = start {
        STATS.with_borrow_mut(|s| s.mipmaps += start.elapsed());
    }
}

pub(super) fn pipelines(start: Option<Instant>, count: usize) {
    if let Some(start) = start {
        STATS.with_borrow_mut(|s| {
            s.pipelines += start.elapsed();
            s.pipeline_count += count;
        });
    }
}
