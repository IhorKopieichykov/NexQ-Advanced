//! Audio time and wall clock, as every engine counts them.

use chrono::TimeZone;

/// What every engine takes: 16 kHz mono.
pub const SAMPLE_RATE: usize = 16_000;

/// Samples in `ms` milliseconds.
pub const fn ms(ms: usize) -> usize {
    SAMPLE_RATE / 1000 * ms
}

/// Timestamps at or above this are epoch ms (2001+); smaller ones are
/// relative to the STT stream's start.
pub const EPOCH_MS_FLOOR: u64 = 1_000_000_000_000;

/// Now, in epoch milliseconds.
pub fn epoch_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// Epoch ms as the log's own local time.
pub fn clock_time(epoch_ms: u64) -> String {
    match chrono::Local.timestamp_millis_opt(epoch_ms as i64) {
        chrono::LocalResult::Single(time) => time.format("%H:%M:%S%.3f").to_string(),
        _ => format!("{epoch_ms} ms"),
    }
}
