//! PedroVodka: test-drive markers and CPU use by thread group, in the log.
//!
//! One thread (`pedrovodka-bench`) does both:
//! - **F11** while the game's window is in front marks a test run: the first
//!   press logs `pedrovodka: bench start`, the next `pedrovodka: bench end`
//!   with its length, and so on (a short system sound confirms each press).
//!   `pedrovodka/Analyze-Log.ps1` reports the frames between the marks apart
//!   from the rest of the session. `LARP_BENCH_KEY=0` turns the key off.
//! - Every 5 seconds a `pedrovodka: cpu` line says how many logical cores
//!   each group of the process's threads kept busy since the last line
//!   (1.00 = one core all the time), out of how many the PC has, and the
//!   five busiest threads. `LARP_CPU_LOG=0` turns it off.
//!
//! Groups: `title` (threads the title created, and its main thread),
//! `translators` (`larp-list-*`, command list translation), `recorders`
//! (`pass recorder`), `streaming` (`dstorage*`), `textures` (detile, upload,
//! landing and heap release workers), `pipelines` (pipeline compilation and
//! the D3D runtime's background compiler), `audio`, `driver` (threads that
//! start in the GPU driver's modules), `layer` (the layer's other named
//! threads) and `other`.
//!
//! Sampling reads each thread's kernel and user time (`GetThreadTimes`) and
//! name (`GetThreadDescription`): about a millisecond every 5 seconds.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, GetThreadId, GetThreadTimes,
    OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtQueryInformationThread(
        thread: *mut c_void,
        class: u32,
        info: *mut c_void,
        len: u32,
        ret_len: *mut u32,
    ) -> i32;
}

const TICK: Duration = Duration::from_millis(50);
const CPU_PERIOD: Duration = Duration::from_secs(5);
const VK_F11: i32 = 0x7A;
/// `ThreadQuerySetWin32StartAddress`.
const THREAD_WIN32_START_ADDRESS: u32 = 9;
/// `GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT`.
const MODULE_FROM_ADDRESS: u32 = 0x4 | 0x2;
/// `MB_OK` and `MB_ICONASTERISK` sounds for a start and an end mark.
const SOUND_START: u32 = 0x0;
const SOUND_END: u32 = 0x40;

/// Thread ids the title created ([`note_title_thread`], [`note_title_handle`]).
static TITLE_THREADS: LazyLock<Mutex<HashSet<u32>>> = LazyLock::new(Default::default);

/// The calling thread is one of the title's (its main thread, a routine it
/// hands the system).
pub fn note_title_thread() {
    // SAFETY: no arguments.
    let id = unsafe { GetCurrentThreadId() };
    note(id);
}

/// A thread the title created (`CreateThread`), by its handle.
pub fn note_title_handle(thread: *mut c_void) {
    // SAFETY: a live thread handle the caller just received.
    let id = unsafe { GetThreadId(thread) };
    if id != 0 {
        note(id);
    }
}

fn note(id: u32) {
    TITLE_THREADS.lock().unwrap_or_else(|e| e.into_inner()).insert(id);
}

/// Off for `0`, `off`, `false` or `no`; on otherwise, including unset.
fn switch(name: &str) -> bool {
    !std::env::var(name)
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Starts the bench thread unless both its parts are off.
pub fn start() {
    let marker = switch("LARP_BENCH_KEY");
    let cpu = switch("LARP_CPU_LOG");
    if !marker && !cpu {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("pedrovodka-bench".into())
        .spawn(move || run(marker, cpu));
    match spawned {
        Ok(_) => tracing::info!(
            marker,
            cpu,
            "pedrovodka: F11 marks a test run (start/end); CPU use by thread group every 5 s (LARP_BENCH_KEY=0, LARP_CPU_LOG=0 turn them off)"
        ),
        Err(error) => tracing::warn!(%error, "pedrovodka: the bench thread did not start"),
    }
}

fn run(marker: bool, cpu: bool) {
    let mut was_down = false;
    let mut open: Option<(u32, Instant)> = None;
    let mut runs = 0u32;
    let mut sampler = Sampler::default();
    let mut next_sample = Instant::now();
    loop {
        if marker {
            let down = key_down(VK_F11) && foreground_is_ours();
            if down && !was_down {
                match open.take() {
                    None => {
                        runs += 1;
                        open = Some((runs, Instant::now()));
                        tracing::info!(run = runs, "pedrovodka: bench start (F11)");
                        beep(SOUND_START);
                    }
                    Some((run, since)) => {
                        let seconds = since.elapsed().as_secs_f32();
                        tracing::info!(run, seconds, "pedrovodka: bench end (F11)");
                        beep(SOUND_END);
                    }
                }
            }
            was_down = down;
        }
        if cpu && Instant::now() >= next_sample {
            next_sample = Instant::now() + CPU_PERIOD;
            sampler.sample();
        }
        std::thread::sleep(TICK);
    }
}

fn key_down(vk: i32) -> bool {
    // SAFETY: a plain query of the key's state.
    unsafe { GetAsyncKeyState(vk) < 0 }
}

/// Whether the window in front belongs to this process (the game's).
fn foreground_is_ours() -> bool {
    // SAFETY: plain queries; a null window yields process id 0.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() {
            return false;
        }
        let mut process = 0u32;
        GetWindowThreadProcessId(window, &mut process);
        process == GetCurrentProcessId()
    }
}

fn beep(kind: u32) {
    // SAFETY: plays a system sound asynchronously.
    unsafe { MessageBeep(kind) };
}

/// The groups a thread's time is counted under, in the order they print.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Title,
    Translators,
    Recorders,
    Streaming,
    Textures,
    Pipelines,
    Audio,
    Driver,
    Layer,
    Other,
}

const GROUPS: usize = 10;

/// A thread's group from whether the title created it, its name and the
/// file name (lower case) of the module its start address is in.
fn classify(title: bool, name: &str, module: &str) -> Group {
    let starts = |prefix: &str| name.starts_with(prefix);
    if title || name == "title-main" || module.starts_with("larp-image-") {
        Group::Title
    } else if starts("larp-list-") {
        Group::Translators
    } else if starts("pass recorder") {
        Group::Recorders
    } else if starts("dstorage") {
        Group::Streaming
    } else if starts("larp-detile")
        || starts("larp-textures")
        || starts("larp-upload")
        || starts("larp-land")
        || starts("larp-heap-release")
    {
        Group::Textures
    } else if starts("larp-pipeline") || starts("D3D Background Thread") {
        Group::Pipelines
    } else if starts("larp XMA") || starts("larp-audio") || starts("larp-haptics") {
        Group::Audio
    } else if module.starts_with("nv") || module.starts_with("amdx") {
        Group::Driver
    } else if starts("larp") || starts("vodka") || starts("pedrovodka") {
        Group::Layer
    } else {
        Group::Other
    }
}

#[derive(Default)]
struct Sampler {
    last: Option<Instant>,
    /// Each thread's kernel + user time at the last sample, in 100 ns units.
    times: HashMap<u32, u64>,
    /// Each thread's start module, which never changes.
    modules: HashMap<u32, String>,
}

impl Sampler {
    fn sample(&mut self) {
        let now = Instant::now();
        let title = TITLE_THREADS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let ids = own_threads();
        let mut times = HashMap::with_capacity(ids.len());
        let mut deltas: Vec<(u64, Group, String)> = Vec::with_capacity(ids.len());
        for id in ids {
            let Some((time, name, module)) = query(id, &mut self.modules) else { continue };
            times.insert(id, time);
            if let Some(&before) = self.times.get(&id) {
                let group = classify(title.contains(&id), &name, &module);
                let label = if name.is_empty() {
                    if module.is_empty() { format!("tid {id}") } else { format!("{module} ({id})") }
                } else {
                    name
                };
                deltas.push((time.saturating_sub(before), group, label));
            }
        }
        // Threads that ended: forget their start modules.
        self.modules.retain(|id, _| times.contains_key(id));
        self.times = times;
        let Some(last) = self.last.replace(now) else { return };
        let wall = now.duration_since(last).as_secs_f64() * 1e7;
        if wall <= 0.0 {
            return;
        }
        let mut groups = [0f64; GROUPS];
        for (delta, group, _) in &deltas {
            groups[*group as usize] += *delta as f64 / wall;
        }
        deltas.sort_by(|a, b| b.0.cmp(&a.0));
        let top = deltas
            .iter()
            .take(5)
            .map(|(delta, _, label)| format!("{label} {:.2}", *delta as f64 / wall))
            .collect::<Vec<_>>()
            .join(", ");
        let total: f64 = groups.iter().sum();
        let of = std::thread::available_parallelism().map_or(0, |n| n.get());
        let g = |group: Group| (groups[group as usize] * 100.0).round() / 100.0;
        tracing::info!(
            cores = (total * 100.0).round() / 100.0,
            of,
            title = g(Group::Title),
            translators = g(Group::Translators),
            recorders = g(Group::Recorders),
            streaming = g(Group::Streaming),
            textures = g(Group::Textures),
            pipelines = g(Group::Pipelines),
            audio = g(Group::Audio),
            driver = g(Group::Driver),
            layer = g(Group::Layer),
            other = g(Group::Other),
            threads = deltas.len(),
            top = %top,
            "pedrovodka: cpu"
        );
    }
}

/// This process's thread ids.
fn own_threads() -> Vec<u32> {
    let mut ids = Vec::with_capacity(256);
    // SAFETY: a snapshot handle closed below; the entry's size is set before
    // each call as the API asks.
    unsafe {
        let me = GetCurrentProcessId();
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return ids;
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        if Thread32First(snap, &mut entry) != 0 {
            loop {
                if entry.th32OwnerProcessID == me && entry.th32ThreadID != 0 {
                    ids.push(entry.th32ThreadID);
                }
                entry.dwSize = size_of::<THREADENTRY32>() as u32;
                if Thread32Next(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    ids
}

/// A thread's kernel + user time (100 ns units), name and start module.
fn query(id: u32, modules: &mut HashMap<u32, String>) -> Option<(u64, String, String)> {
    // SAFETY: a handle opened and closed here, for a thread of this process;
    // the description is the system's string, freed with `LocalFree`.
    unsafe {
        let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id);
        if thread.is_null() {
            return None;
        }
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let ok = GetThreadTimes(thread, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        let time = ticks(kernel) + ticks(user);

        let mut name = String::new();
        let mut text: *mut u16 = std::ptr::null_mut();
        if GetThreadDescription(thread, &mut text) >= 0 && !text.is_null() {
            let mut n = 0;
            while n < 256 && *text.add(n) != 0 {
                n += 1;
            }
            name = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
            LocalFree(text.cast());
        }

        let module = match modules.get(&id) {
            Some(module) => module.clone(),
            None => {
                let module = start_module(thread);
                modules.insert(id, module.clone());
                module
            }
        };
        CloseHandle(thread);
        ok.then_some((time, name, module))
    }
}

/// The file name (lower case) of the module a thread started in, or empty.
///
/// # Safety
/// `thread` is a live handle with query rights.
unsafe fn start_module(thread: *mut c_void) -> String {
    let mut start = 0usize;
    // SAFETY: the caller's handle; `start` is a pointer-sized out value.
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            THREAD_WIN32_START_ADDRESS,
            (&raw mut start).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status < 0 || start == 0 {
        return String::new();
    }
    let mut module = std::ptr::null_mut();
    // SAFETY: an address lookup that leaves the module's reference count alone.
    if unsafe { GetModuleHandleExW(MODULE_FROM_ADDRESS, start as *const u16, &mut module) } == 0 {
        return String::new();
    }
    let mut path = [0u16; 520];
    // SAFETY: the buffer's length in characters.
    let n = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
    let path = String::from_utf16_lossy(&path[..n.min(path.len())]);
    path.rsplit(['\\', '/']).next().unwrap_or_default().to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_fall_in_their_groups() {
        assert_eq!(classify(true, "", ""), Group::Title);
        assert_eq!(classify(false, "title-main", "vodka.exe"), Group::Title);
        assert_eq!(classify(false, "", "larp-image-b99f876b74d4a77f.dll"), Group::Title);
        assert_eq!(classify(false, "larp-list-3", "vodka.exe"), Group::Translators);
        assert_eq!(classify(false, "pass recorder", "vodka.exe"), Group::Recorders);
        assert_eq!(classify(false, "dstorage burst 2", "vodka.exe"), Group::Streaming);
        assert_eq!(classify(false, "larp-detile", "vodka.exe"), Group::Textures);
        assert_eq!(classify(false, "larp-pipelines-0", "vodka.exe"), Group::Pipelines);
        assert_eq!(classify(false, "D3D Background Thread (0)", "d3d12core.dll"), Group::Pipelines);
        assert_eq!(classify(false, "larp XMA decoder 1", "vodka.exe"), Group::Audio);
        assert_eq!(classify(false, "", "nvwgf2umx.dll"), Group::Driver);
        assert_eq!(classify(false, "larp-frame-pacer", "vodka.exe"), Group::Layer);
        assert_eq!(classify(false, "", "ntdll.dll"), Group::Other);
    }

    #[test]
    fn switches_turn_off_only_on_off_words() {
        // SAFETY: test-only variables no other test reads.
        unsafe {
            std::env::set_var("PEDROVODKA_TEST_SWITCH_A", "0");
            std::env::set_var("PEDROVODKA_TEST_SWITCH_B", " Off ");
            std::env::set_var("PEDROVODKA_TEST_SWITCH_C", "1");
        }
        assert!(!switch("PEDROVODKA_TEST_SWITCH_A"));
        assert!(!switch("PEDROVODKA_TEST_SWITCH_B"));
        assert!(switch("PEDROVODKA_TEST_SWITCH_C"));
        assert!(switch("PEDROVODKA_TEST_SWITCH_UNSET"));
    }
}
