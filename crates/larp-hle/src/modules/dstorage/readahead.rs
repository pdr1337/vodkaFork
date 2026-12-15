//! PedroVodka: read-ahead of queued file reads into the system's file cache.
//!
//! A worker reads one request at a time and waits for the disk before its
//! next, so 2-4 workers keep the SSD at a queue depth of 2-4. Driving fast,
//! the title submits a few thousand small reads (about 30 KB each) at once;
//! at about 1 ms each they waited ~230 ms on average in the queue (up to
//! 1.6 s), long enough for nearby roads to stay on low-detail models.
//!
//! At each Submit, every file read up to [`MAX_LEN`] is also handed to a few
//! read-ahead threads ([`hint`]), which read its range into a scratch
//! buffer and throw it away. The game's files are opened buffered, so the
//! bytes stay in the system's file cache, and the worker's own read later
//! copies them from memory instead of waiting for the disk. The read-ahead
//! threads spend nearly all their time blocked in the read, so they raise
//! the SSD's queue depth without competing much for the CPU, unlike more
//! workers (which also decode and copy: 6 workers cost ~2 FPS on a 6-core
//! CPU in testing). Nothing the title sees depends on them: a hint that is
//! late, dropped or fails only leaves the worker's read as it was.
//!
//! `LARP_DSTORAGE_READAHEAD`: unset = [`DEFAULT_THREADS`] threads; `0` or
//! `off` turns read-ahead off; a number sets the threads (1-32).

use std::collections::VecDeque;
use std::os::windows::fs::FileExt;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Instant;

use super::{File, Instance, Request, add_ref_instance, backlog, release};

/// Reads larger than this are left to the workers (they gain little and
/// would grow each thread's scratch buffer).
const MAX_LEN: u32 = 1 << 20;
/// Hints beyond this many waiting are dropped.
const MAX_QUEUED: usize = 8192;
const DEFAULT_THREADS: usize = 8;
const MAX_THREADS: usize = 32;

/// A range to read ahead, holding a reference on its file until done.
struct Item {
    file: *mut Instance<File>,
    offset: u64,
    len: u32,
}

// SAFETY: the item holds its own reference on the file object (taken in
// `hint`, released on drop); the file's state is shared by design (`File`'s
// reader pool is behind a mutex, `seek_read` takes `&self`).
unsafe impl Send for Item {}

impl Drop for Item {
    fn drop(&mut self) {
        release(self.file);
    }
}

struct Queue {
    items: Mutex<VecDeque<Item>>,
    ready: Condvar,
}

/// The threads asked for by `LARP_DSTORAGE_READAHEAD`.
fn threads_for(asked: Option<&str>) -> usize {
    match asked.map(str::trim) {
        None | Some("") => DEFAULT_THREADS,
        Some(v) if v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") => 0,
        Some(v) => v.parse::<usize>().map_or(DEFAULT_THREADS, |n| n.min(MAX_THREADS)),
    }
}

fn queue() -> Option<&'static Queue> {
    static QUEUE: OnceLock<Queue> = OnceLock::new();
    static STARTED: OnceLock<bool> = OnceLock::new();
    let started = *STARTED.get_or_init(|| {
        let threads = threads_for(std::env::var("LARP_DSTORAGE_READAHEAD").ok().as_deref());
        if threads == 0 {
            tracing::info!("dstorage: read-ahead off (LARP_DSTORAGE_READAHEAD=0)");
            return false;
        }
        let queue = QUEUE.get_or_init(|| Queue { items: Mutex::new(VecDeque::new()), ready: Condvar::new() });
        let mut spawned = 0;
        for i in 0..threads {
            let builder = std::thread::Builder::new().name(format!("dstorage readahead {i}"));
            if builder.spawn(move || run(queue)).is_ok() {
                spawned += 1;
            }
        }
        tracing::info!(
            threads = spawned,
            max_kb = MAX_LEN >> 10,
            "dstorage: read-ahead into the file cache (LARP_DSTORAGE_READAHEAD sets the threads, 0 turns it off)"
        );
        spawned > 0
    });
    if started { QUEUE.get() } else { None }
}

/// Queues `request`'s file range for read-ahead, if it is a file read of at
/// most [`MAX_LEN`] bytes.
pub(super) fn hint(request: &Request) {
    let Some(file) = request.file_source() else { return };
    if request.source_size == 0 || request.source_size > MAX_LEN {
        return;
    }
    let Some(queue) = queue() else { return };
    let mut items = queue.items.lock().unwrap_or_else(|e| e.into_inner());
    if items.len() >= MAX_QUEUED {
        drop(items);
        backlog::readahead_dropped();
        return;
    }
    add_ref_instance(file);
    items.push_back(Item { file, offset: request.offset, len: request.source_size });
    drop(items);
    queue.ready.notify_one();
}

fn run(queue: &'static Queue) {
    let mut scratch: Vec<u8> = Vec::new();
    loop {
        let item = {
            let mut items = queue.items.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(item) = items.pop_front() {
                    break item;
                }
                items = queue.ready.wait(items).unwrap_or_else(|e| e.into_inner());
            }
        };
        let len = item.len as usize;
        if scratch.len() < len {
            scratch.resize(len, 0);
        }
        // SAFETY: the item holds a reference on its file object.
        let entry = &unsafe { &*item.file }.state;
        let owned = entry.reader();
        let file = owned.as_ref().unwrap_or(&entry.file);
        let reading = Instant::now();
        let mut done = 0;
        while done < len {
            match file.seek_read(&mut scratch[done..len], item.offset + done as u64) {
                Ok(0) | Err(_) => break,
                Ok(n) => done += n,
            }
        }
        backlog::readahead(reading.elapsed(), done);
        if let Some(reader) = owned {
            entry.readers.lock().unwrap_or_else(|e| e.into_inner()).push(reader);
        }
        drop(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_follow_the_switch() {
        assert_eq!(threads_for(None), DEFAULT_THREADS);
        assert_eq!(threads_for(Some("")), DEFAULT_THREADS);
        assert_eq!(threads_for(Some("0")), 0);
        assert_eq!(threads_for(Some(" off ")), 0);
        assert_eq!(threads_for(Some("16")), 16);
        assert_eq!(threads_for(Some("500")), MAX_THREADS);
        assert_eq!(threads_for(Some("many")), DEFAULT_THREADS);
    }
}
