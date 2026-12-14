//! Release builds: a short line about the storage queue every ten seconds
//! while reads run, so a log shows whether streaming falls behind (for
//! example, roads that stay on low-detail models while driving fast). The
//! counters are relaxed atomics updated beside the scheduler's own work.
//! `LARP_DSTORAGE_BACKLOG_LOG=0` turns the line off.
//!
//! Each line covers the reads started since the last line:
//! - `reads` and `burst_reads`: reads started, and those the overflow
//!   workers took;
//! - `staging_waits`: times a free worker found no read that fit in the
//!   staging limit;
//! - `peak_queued`: most reads waiting for a worker at a Submit;
//! - `peak_staged_mb` and `staging_mb`: most staging held, and the limit.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

const PERIOD_MS: u64 = 10_000;

static READS: AtomicU64 = AtomicU64::new(0);
static BURST_READS: AtomicU64 = AtomicU64::new(0);
static STAGING_WAITS: AtomicU64 = AtomicU64::new(0);
static PEAK_QUEUED: AtomicU64 = AtomicU64::new(0);
static PEAK_STAGED: AtomicU64 = AtomicU64::new(0);
/// The staging limit in force, for the line.
static LIMIT: AtomicU64 = AtomicU64::new(0);
/// Milliseconds after `base()` of the last line.
static LAST_MS: AtomicU64 = AtomicU64::new(0);

fn base() -> Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("LARP_DSTORAGE_BACKLOG_LOG")
            .is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false"))
    })
}

/// A worker started a read; `staged` is the staging held with it.
pub(super) fn started(burst: bool, staged: u64) {
    READS.fetch_add(1, Relaxed);
    if burst {
        BURST_READS.fetch_add(1, Relaxed);
    }
    PEAK_STAGED.fetch_max(staged, Relaxed);
}

/// A free worker found nothing that fit in staging.
pub(super) fn staging_wait() {
    STAGING_WAITS.fetch_add(1, Relaxed);
}

/// The scheduler's staging limit changed.
pub(super) fn limit(bytes: u64) {
    LIMIT.store(bytes, Relaxed);
}

/// Reads waiting for a worker after a Submit.
pub(super) fn queued(reads: usize) {
    PEAK_QUEUED.fetch_max(reads as u64, Relaxed);
}

/// Prints and resets the counters when a period has passed. Call without
/// the scheduler lock.
pub(super) fn report() {
    if !enabled() {
        return;
    }
    let now = base().elapsed().as_millis() as u64;
    let last = LAST_MS.load(Relaxed);
    if now.saturating_sub(last) < PERIOD_MS
        || LAST_MS.compare_exchange(last, now, Relaxed, Relaxed).is_err()
    {
        return;
    }
    let reads = READS.swap(0, Relaxed);
    let burst_reads = BURST_READS.swap(0, Relaxed);
    let staging_waits = STAGING_WAITS.swap(0, Relaxed);
    let peak_queued = PEAK_QUEUED.swap(0, Relaxed);
    let peak_staged = PEAK_STAGED.swap(0, Relaxed);
    if reads == 0 {
        return;
    }
    tracing::info!(
        reads,
        burst_reads,
        staging_waits,
        peak_queued,
        peak_staged_mb = peak_staged >> 20,
        staging_mb = LIMIT.load(Relaxed) >> 20,
        "dstorage: backlog (LARP_DSTORAGE_BACKLOG_LOG=0 hides this)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_keep_the_largest_value() {
        queued(3);
        queued(9);
        queued(4);
        assert!(PEAK_QUEUED.load(Relaxed) >= 9);
        started(true, 5 << 20);
        started(false, 2 << 20);
        assert!(PEAK_STAGED.load(Relaxed) >= 5 << 20);
        assert!(BURST_READS.load(Relaxed) >= 1);
    }
}
