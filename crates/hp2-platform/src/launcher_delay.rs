//! Launcher presentation throttling.

/// Suspends the current thread for at least the requested duration.
pub fn delay_ms(ms: u32) {
    std::thread::sleep(std::time::Duration::from_millis(u64::from(ms)));
}
