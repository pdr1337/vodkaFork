//! Release builds: a short line about the storage queue every ten seconds
//! while reads run, so a log shows whether streaming falls behind (for
//! example, roads that stay on low-detail models while driving fast) and
//! why. The counters are relaxed atomics updated beside the scheduler's own
//! work. `LARP_DSTORAGE_BACKLOG_LOG=0` turns the line off.
//!
//! Each line covers the reads started since the last line:
//! - `reads` and `burst_reads`: reads started, and those the overflow
//!   workers took;
//! - `staging_waits`: times a free worker found no read that fit in the
//!   staging limit;
//! - `peak_queued`: most reads waiting for a worker at a Submit;
//! - `peak_staged_mb` and `staging_mb`: most staging held, and the limit;
//! - `wait_avg_ms`, `wait_max_ms`, `waits_over_100ms`: how long reads waited
//!   in the queue between the title's Submit and a worker taking them (the
//!   delay the title sees before its data even starts to load);
//! - `run_avg_ms`, `run_max_ms`: how long a worker spent on each read
//!   (disk, decompression, copies);
//! - `disk_reads`, `disk_mb`, `disk_avg_ms`, `disk_max_ms`: the file reads
//!   inside them, timed around the system's read of the game's files (the
//!   SSD's share; reads served by the decoded-result store are not in it);
//! - `workers` and `busy_pct`: the workers, and the share of their time
//!   spent running reads. Near 100 with a long wait: each read costs too
//!   much (or the CPU gives the workers too little time). Low with a long
//!   wait: the reads are held back elsewhere.
//! - `ahead_reads`, `ahead_mb`, `ahead_avg_ms`, `ahead_dropped`: the
//!   read-ahead threads' reads into the file cache (`super::readahead`).
//!   When it works, `disk_avg_ms` (the workers' own reads) falls toward a
//!   memory copy and the queue wait with it.
//! - `lock_wait_ms`, `lock_wait_max_ms`: the workers' total and longest wait
//!   for the scheduler's lock over the period.
//! - `checks`, `check_wait_ms`, `check_held_ms`, `check_held_max_ms`,
//!   `check_queued_avg`: the pager's in-flight checks, which walk every
//!   queued read with the lock held: how many, their total wait for the
//!   lock and time holding it, the longest hold, and the reads they walked.
//! - `boosts`, `boosted_reads`: adaptive priority (`LARP_DSTORAGE_BOOST`).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

const PERIOD_MS: u64 = 10_000;
const SLOW_WAIT_US: u64 = 100_000;

static READS: AtomicU64 = AtomicU64::new(0);
static BURST_READS: AtomicU64 = AtomicU64::new(0);
static STAGING_WAITS: AtomicU64 = AtomicU64::new(0);
static PEAK_QUEUED: AtomicU64 = AtomicU64::new(0);
static PEAK_STAGED: AtomicU64 = AtomicU64::new(0);
/// Queue waits and runs of reads that finished, in microseconds.
static RAN: AtomicU64 = AtomicU64::new(0);
static WAIT_US: AtomicU64 = AtomicU64::new(0);
static WAIT_MAX_US: AtomicU64 = AtomicU64::new(0);
static SLOW_WAITS: AtomicU64 = AtomicU64::new(0);
static RUN_US: AtomicU64 = AtomicU64::new(0);
static RUN_MAX_US: AtomicU64 = AtomicU64::new(0);
/// File reads (not memory sources), their bytes and time in microseconds.
static DISK_READS: AtomicU64 = AtomicU64::new(0);
static DISK_BYTES: AtomicU64 = AtomicU64::new(0);
static DISK_US: AtomicU64 = AtomicU64::new(0);
static DISK_MAX_US: AtomicU64 = AtomicU64::new(0);
/// Read-ahead (`super::readahead`): reads done, bytes, time; hints dropped.
static AHEAD_READS: AtomicU64 = AtomicU64::new(0);
static AHEAD_BYTES: AtomicU64 = AtomicU64::new(0);
static AHEAD_US: AtomicU64 = AtomicU64::new(0);
static AHEAD_DROPPED: AtomicU64 = AtomicU64::new(0);
/// Workers' waits for the scheduler's lock, in microseconds.
static LOCK_WAIT_US: AtomicU64 = AtomicU64::new(0);
static LOCK_WAIT_MAX_US: AtomicU64 = AtomicU64::new(0);
/// The pager's in-flight checks (`super::destination_in_flight`): count,
/// their wait for the lock and the time they held it walking the queue, and
/// the reads queued they walked.
static CHECKS: AtomicU64 = AtomicU64::new(0);
static CHECK_WAIT_US: AtomicU64 = AtomicU64::new(0);
static CHECK_HELD_US: AtomicU64 = AtomicU64::new(0);
static CHECK_HELD_MAX_US: AtomicU64 = AtomicU64::new(0);
static CHECK_QUEUED: AtomicU64 = AtomicU64::new(0);
/// Adaptive priority (`super::Boost`): times a worker raised its priority,
/// and reads run raised.
static BOOSTS: AtomicU64 = AtomicU64::new(0);
static BOOSTED_READS: AtomicU64 = AtomicU64::new(0);
/// Workers started (primary and overflow).
static WORKERS: AtomicU64 = AtomicU64::new(0);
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

fn micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

/// A worker started a read; `staged` is the staging held with it.
pub(super) fn started(burst: bool, staged: u64) {
    READS.fetch_add(1, Relaxed);
    if burst {
        BURST_READS.fetch_add(1, Relaxed);
    }
    PEAK_STAGED.fetch_max(staged, Relaxed);
}

/// A read finished: `wait` in the queue before a worker took it, `run` on
/// the worker.
pub(super) fn ran(wait: Duration, run: Duration) {
    let (wait, run) = (micros(wait), micros(run));
    RAN.fetch_add(1, Relaxed);
    WAIT_US.fetch_add(wait, Relaxed);
    WAIT_MAX_US.fetch_max(wait, Relaxed);
    if wait >= SLOW_WAIT_US {
        SLOW_WAITS.fetch_add(1, Relaxed);
    }
    RUN_US.fetch_add(run, Relaxed);
    RUN_MAX_US.fetch_max(run, Relaxed);
}

/// A read from a file of `bytes` took `time`.
pub(super) fn disk(time: Duration, bytes: usize) {
    let time = micros(time);
    DISK_READS.fetch_add(1, Relaxed);
    DISK_BYTES.fetch_add(bytes as u64, Relaxed);
    DISK_US.fetch_add(time, Relaxed);
    DISK_MAX_US.fetch_max(time, Relaxed);
}

/// A read-ahead of `bytes` took `time`.
pub(super) fn readahead(time: Duration, bytes: usize) {
    AHEAD_READS.fetch_add(1, Relaxed);
    AHEAD_BYTES.fetch_add(bytes as u64, Relaxed);
    AHEAD_US.fetch_add(micros(time), Relaxed);
}

/// A worker waited `time` for the scheduler's lock.
pub(super) fn lock_wait(time: Duration) {
    let time = micros(time);
    LOCK_WAIT_US.fetch_add(time, Relaxed);
    LOCK_WAIT_MAX_US.fetch_max(time, Relaxed);
}

/// An in-flight check waited `wait` for the lock and held it `held` over
/// `queued` reads.
pub(super) fn in_flight_check(wait: Duration, held: Duration, queued: usize) {
    let held = micros(held);
    CHECKS.fetch_add(1, Relaxed);
    CHECK_WAIT_US.fetch_add(micros(wait), Relaxed);
    CHECK_HELD_US.fetch_add(held, Relaxed);
    CHECK_HELD_MAX_US.fetch_max(held, Relaxed);
    CHECK_QUEUED.fetch_add(queued as u64, Relaxed);
}

/// A worker raised its priority.
pub(super) fn boosted() {
    BOOSTS.fetch_add(1, Relaxed);
}

/// A worker ran a read raised.
pub(super) fn boosted_read() {
    BOOSTED_READS.fetch_add(1, Relaxed);
}

/// A read-ahead hint was dropped (its queue was full).
pub(super) fn readahead_dropped() {
    AHEAD_DROPPED.fetch_add(1, Relaxed);
}

/// The workers that started.
pub(super) fn workers(n: usize) {
    WORKERS.store(n as u64, Relaxed);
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

/// Milliseconds with one decimal.
fn ms(us: u64) -> f64 {
    (us as f64 / 100.0).round() / 10.0
}

/// An average in milliseconds with two decimals.
fn avg_ms(total_us: u64, n: u64) -> f64 {
    if n == 0 { 0.0 } else { (total_us as f64 / n as f64 / 10.0).round() / 100.0 }
}

/// The share of `workers` workers' time over `period_us` spent running.
fn busy_pct(run_us: u64, workers: u64, period_us: u64) -> f64 {
    if workers == 0 || period_us == 0 {
        return 0.0;
    }
    (run_us as f64 * 100.0 / (workers as f64 * period_us as f64) * 10.0).round() / 10.0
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
    let period_us = now.saturating_sub(last) * 1000;
    let reads = READS.swap(0, Relaxed);
    let burst_reads = BURST_READS.swap(0, Relaxed);
    let staging_waits = STAGING_WAITS.swap(0, Relaxed);
    let peak_queued = PEAK_QUEUED.swap(0, Relaxed);
    let peak_staged = PEAK_STAGED.swap(0, Relaxed);
    let ran = RAN.swap(0, Relaxed);
    let wait_us = WAIT_US.swap(0, Relaxed);
    let wait_max_us = WAIT_MAX_US.swap(0, Relaxed);
    let waits_over_100ms = SLOW_WAITS.swap(0, Relaxed);
    let run_us = RUN_US.swap(0, Relaxed);
    let run_max_us = RUN_MAX_US.swap(0, Relaxed);
    let disk_reads = DISK_READS.swap(0, Relaxed);
    let disk_bytes = DISK_BYTES.swap(0, Relaxed);
    let disk_us = DISK_US.swap(0, Relaxed);
    let disk_max_us = DISK_MAX_US.swap(0, Relaxed);
    let ahead_reads = AHEAD_READS.swap(0, Relaxed);
    let ahead_bytes = AHEAD_BYTES.swap(0, Relaxed);
    let ahead_us = AHEAD_US.swap(0, Relaxed);
    let ahead_dropped = AHEAD_DROPPED.swap(0, Relaxed);
    let lock_wait_us = LOCK_WAIT_US.swap(0, Relaxed);
    let lock_wait_max_us = LOCK_WAIT_MAX_US.swap(0, Relaxed);
    let checks = CHECKS.swap(0, Relaxed);
    let check_wait_us = CHECK_WAIT_US.swap(0, Relaxed);
    let check_held_us = CHECK_HELD_US.swap(0, Relaxed);
    let check_held_max_us = CHECK_HELD_MAX_US.swap(0, Relaxed);
    let check_queued = CHECK_QUEUED.swap(0, Relaxed);
    let boosts = BOOSTS.swap(0, Relaxed);
    let boosted_reads = BOOSTED_READS.swap(0, Relaxed);
    if reads == 0 {
        return;
    }
    let workers = WORKERS.load(Relaxed);
    tracing::info!(
        reads,
        burst_reads,
        staging_waits,
        peak_queued,
        peak_staged_mb = peak_staged >> 20,
        staging_mb = LIMIT.load(Relaxed) >> 20,
        wait_avg_ms = avg_ms(wait_us, ran),
        wait_max_ms = ms(wait_max_us),
        waits_over_100ms,
        run_avg_ms = avg_ms(run_us, ran),
        run_max_ms = ms(run_max_us),
        disk_reads,
        disk_mb = disk_bytes >> 20,
        disk_avg_ms = avg_ms(disk_us, disk_reads),
        disk_max_ms = ms(disk_max_us),
        workers,
        busy_pct = busy_pct(run_us, workers, period_us),
        ahead_reads,
        ahead_mb = ahead_bytes >> 20,
        ahead_avg_ms = avg_ms(ahead_us, ahead_reads),
        ahead_dropped,
        lock_wait_ms = ms(lock_wait_us),
        lock_wait_max_ms = ms(lock_wait_max_us),
        checks,
        check_wait_ms = ms(check_wait_us),
        check_held_ms = ms(check_held_us),
        check_held_max_ms = ms(check_held_max_us),
        check_queued_avg = check_queued.checked_div(checks).unwrap_or(0),
        boosts,
        boosted_reads,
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
        ran(Duration::from_millis(150), Duration::from_millis(2));
        assert!(SLOW_WAITS.load(Relaxed) >= 1);
        assert!(WAIT_MAX_US.load(Relaxed) >= 150_000);
    }

    #[test]
    fn line_numbers_round_as_printed() {
        assert_eq!(ms(1_234), 1.2);
        assert_eq!(avg_ms(3_000, 4), 0.75);
        assert_eq!(avg_ms(5, 0), 0.0);
        // 4 workers for 10 s = 40 s of worker time; 10 s of it running.
        assert_eq!(busy_pct(10_000_000, 4, 10_000_000), 25.0);
        assert_eq!(busy_pct(1, 0, 10), 0.0);
    }
}
