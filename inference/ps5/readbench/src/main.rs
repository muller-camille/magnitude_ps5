//! How fast a PS5 reads a file under `/data`, as a payload (`build.sh magnitude-ps5-readbench`,
//! `send.sh`): for each way of opening it (through the page cache, and `O_DIRECT`), each read size
//! and each number of reads in flight, the MB/s of reading a region of the file no earlier case
//! read. The engine streams a model's experts with reads of about 1 MiB, eight in flight, and
//! read 107 MB/s through the cache in a title (2026-12-13).
//!
//!   readbench [file] [MiB per case]
//!   readbench watch <seconds> [file]
//!
//! elfldr starts a payload with no arguments: then they are read from [`ARGUMENTS`].

// The calls the SDK lacks and std makes (its threads' names, its backtraces' modules).
use ps5_std_rt as _;
use std::alloc::{alloc, dealloc, Layout};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MODEL: &str = "/data/Magnitude/models/Qwen4-35B-A3B-GGUF/UD-Q3_K_XL/Qwen4-35B-A3B-UD-Q3_K_XL-00002-of-00002.gguf";
const MIB: u64 = 1 << 20;
/// FreeBSD's `O_DIRECT`.
const O_DIRECT: i32 = 0x0001_0000;
/// A buffer's alignment, which direct reads need.
const ALIGN: usize = 64 << 10;
/// The most a case reads for: a slow one stops early, its rate from what it read.
const CASE_TIME: Duration = Duration::from_secs(20);
/// Where a run elfldr starts, which gives a payload no arguments, finds them.
const ARGUMENTS: &str = "/data/readbench.args";

/// A buffer of `bytes` at [`ALIGN`].
struct Buffer {
    at: *mut u8,
    layout: Layout,
}

impl Buffer {
    fn new(bytes: usize) -> Self {
        let layout = Layout::from_size_align(bytes, ALIGN).expect("a buffer's layout");
        // SAFETY: a layout of a nonzero size.
        let at = unsafe { alloc(layout) };
        assert!(!at.is_null(), "no memory for a {bytes}-byte buffer");
        Self { at, layout }
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: the block allocated for this buffer, which it alone holds.
        unsafe { std::slice::from_raw_parts_mut(self.at, self.layout.size()) }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: the block `new` allocated with this layout.
        unsafe { dealloc(self.at, self.layout) }
    }
}

/// Reads `total` bytes of `file` from `start` in reads of `size`, `depth` threads each taking the
/// next read in turn: the bytes read and the seconds taken.
fn case(file: &Arc<File>, start: u64, total: u64, size: u64, depth: usize) -> (u64, f64) {
    let next = Arc::new(AtomicU64::new(0));
    let read = Arc::new(AtomicU64::new(0));
    let began = Instant::now();
    let workers = (0..depth)
        .map(|_| {
            let (file, next, read) = (Arc::clone(file), Arc::clone(&next), Arc::clone(&read));
            std::thread::spawn(move || {
                let mut buffer = Buffer::new(size as usize);
                loop {
                    let offset = next.fetch_add(size, Ordering::Relaxed);
                    if offset >= total || began.elapsed() > CASE_TIME {
                        return;
                    }
                    match file.read_at(buffer.bytes(), start + offset) {
                        Ok(bytes) => {
                            read.fetch_add(bytes as u64, Ordering::Relaxed);
                        }
                        Err(error) => {
                            println!("    read at {} failed: {error}", start + offset);
                            return;
                        }
                    }
                }
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        let _ = worker.join();
    }
    (read.load(Ordering::Relaxed), began.elapsed().as_secs_f64())
}

/// `readbench random [window MiB] [file]`: reads of a size at places spread over the whole file, as the
/// engine reads a model's experts, `depth` threads each taking the next place in turn, for each
/// size, depth and way of opening; the MB/s of each.
fn random(path: &str, window: u64) {
    let length = match std::fs::metadata(path) {
        Ok(metadata) => metadata.len(),
        Err(error) => return println!("readbench: {path}: {error}"),
    };
    // Places within the first `window` bytes past the file's first GiB, when one is given.
    let (base_offset, length) = match window {
        0 => (0, length),
        window => (1024 * MIB, window.min(length - 1024 * MIB)),
    };
    println!("readbench: places within {} MiB", length / MIB);
    println!("readbench: random reads over {path}, {} MiB", length / MIB);
    // A place for each read: a fixed scramble of the file's 4 MiB slots, from a seed the clock
    // picks, so no run rereads another's places.
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos() as u64).unwrap_or(1) | 1;
    let slots = length / (4 * MIB) - 1;
    let place = Arc::new(move |index: u64, size: u64| {
        let mut x = seed ^ index.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x ^= x >> 31;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 29;
        // Within its slot, at a 4 KiB boundary, as an expert's part lies.
        base_offset + (x % slots) * 4 * MIB + ((x >> 40) % ((4 * MIB - size) / 4096 + 1)) * 4096
    });
    let mut index = 0u64;
    for direct in [false, true] {
        let file = match open(path, direct) {
            Ok(file) => Arc::new(file),
            Err(error) => {
                println!("{}: cannot open: {error}", if direct { "O_DIRECT" } else { "cached" });
                continue;
            }
        };
        for size in [256 << 10, 832 << 10, 4 * MIB] {
            for depth in [8usize, 32] {
                let reads = (256 * MIB / size).max(64);
                let next = Arc::new(AtomicU64::new(0));
                let read = Arc::new(AtomicU64::new(0));
                let base = index;
                index += reads;
                let began = Instant::now();
                let workers = (0..depth)
                    .map(|_| {
                        let (file, next, read, place) = (Arc::clone(&file), Arc::clone(&next), Arc::clone(&read), Arc::clone(&place));
                        std::thread::spawn(move || {
                            let mut buffer = Buffer::new(size as usize);
                            loop {
                                let at = next.fetch_add(1, Ordering::Relaxed);
                                if at >= reads || began.elapsed() > CASE_TIME {
                                    return;
                                }
                                match file.read_at(buffer.bytes(), place(base + at, size)) {
                                    Ok(bytes) => {
                                        read.fetch_add(bytes as u64, Ordering::Relaxed);
                                    }
                                    Err(error) => return println!("    a read failed: {error}"),
                                }
                            }
                        })
                    })
                    .collect::<Vec<_>>();
                for worker in workers {
                    let _ = worker.join();
                }
                let seconds = began.elapsed().as_secs_f64();
                let bytes = read.load(Ordering::Relaxed);
                println!(
                    "{:8} random {:>4} KiB reads, {:>2} in flight: {:>6.0} MB/s, {:>6.2} ms a read ({} reads in {seconds:.2} s)",
                    if direct { "O_DIRECT" } else { "cached" },
                    size >> 10,
                    depth,
                    bytes as f64 / seconds / 1e6,
                    seconds * 1e3 * depth as f64 / (bytes / size).max(1) as f64,
                    bytes / size
                );
            }
        }
    }
    println!("readbench: done");
}

/// libkernel's asynchronous reads, as games read their files (their layout as PS4 homebrew
/// headers give it).
#[repr(C)]
struct AioResult {
    value: i64,
    state: u32,
}

#[repr(C)]
struct AioRequest {
    offset: i64,
    bytes: usize,
    buffer: *mut u8,
    result: *mut AioResult,
    fd: i32,
}

extern "C" {
    fn sceKernelAioSubmitReadCommandsMultiple(requests: *mut AioRequest, count: i32, priority: i32, ids: *mut i32) -> i32;
    fn sceKernelAioWaitRequests(ids: *mut i32, count: i32, states: *mut i32, mode: u32, timeout: *mut u32) -> i32;
    fn sceKernelAioDeleteRequests(ids: *mut i32, count: i32, results: *mut i32) -> i32;
}

/// `readbench aio [file]`: the random reads of [`random`], submitted to libkernel's asynchronous
/// reads `depth` at a time and waited on together.
fn aio(path: &str) {
    use std::os::fd::AsRawFd;
    let length = match std::fs::metadata(path) {
        Ok(metadata) => metadata.len(),
        Err(error) => return println!("readbench: {path}: {error}"),
    };
    println!("readbench: asynchronous random reads over {path}, {} MiB", length / MIB);
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos() as u64).unwrap_or(1) | 1;
    let slots = length / (4 * MIB) - 1;
    let place = |index: u64, size: u64| {
        let mut x = seed ^ index.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x ^= x >> 31;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 29;
        (x % slots) * 4 * MIB + ((x >> 40) % ((4 * MIB - size) / 4096 + 1)) * 4096
    };
    let mut index = 0u64;
    for direct in [false, true] {
        let file = match open(path, direct) {
            Ok(file) => file,
            Err(error) => {
                println!("{}: cannot open: {error}", if direct { "O_DIRECT" } else { "cached" });
                continue;
            }
        };
        for size in [256u64 << 10, 832 << 10, 4 * MIB] {
            for depth in [8usize, 32, 64] {
                let reads = (256 * MIB / size).max(64);
                let mut buffers = (0..depth).map(|_| Buffer::new(size as usize)).collect::<Vec<_>>();
                let mut results = (0..depth).map(|_| AioResult { value: 0, state: 0 }).collect::<Vec<_>>();
                let (mut done, mut bytes, mut failed) = (0u64, 0u64, None);
                let began = Instant::now();
                while done < reads && began.elapsed() < CASE_TIME && failed.is_none() {
                    let count = depth.min((reads - done) as usize);
                    let mut requests = (0..count)
                        .map(|slot| AioRequest {
                            offset: place(index + done + slot as u64, size) as i64,
                            bytes: size as usize,
                            buffer: buffers[slot].at,
                            result: &mut results[slot],
                            fd: file.as_raw_fd(),
                        })
                        .collect::<Vec<_>>();
                    let mut ids = vec![0i32; count];
                    let mut states = vec![0i32; count];
                    // SAFETY: requests, results and buffers that outlive the wait below.
                    let submitted = unsafe { sceKernelAioSubmitReadCommandsMultiple(requests.as_mut_ptr(), count as i32, 3, ids.as_mut_ptr()) };
                    if submitted != 0 {
                        failed = Some(format!("submit: {submitted:#x}"));
                        break;
                    }
                    // SAFETY: the ids just submitted; wait for all of them (mode AND), no timeout.
                    let waited = unsafe { sceKernelAioWaitRequests(ids.as_mut_ptr(), count as i32, states.as_mut_ptr(), 1, std::ptr::null_mut()) };
                    let mut outcomes = vec![0i32; count];
                    // SAFETY: the same ids, done with.
                    unsafe { sceKernelAioDeleteRequests(ids.as_mut_ptr(), count as i32, outcomes.as_mut_ptr()) };
                    if waited != 0 {
                        failed = Some(format!("wait: {waited:#x}"));
                        break;
                    }
                    for result in &results[..count] {
                        match result.value {
                            value if value > 0 => bytes += value as u64,
                            value => {
                                failed = Some(format!("a read returned {value:#x}, state {}", result.state));
                            }
                        }
                    }
                    done += count as u64;
                    drop(requests.drain(..));
                }
                buffers.clear();
                index += reads;
                let seconds = began.elapsed().as_secs_f64();
                println!(
                    "{:8} aio random {:>4} KiB reads, {:>2} at once: {:>6.0} MB/s ({} reads in {seconds:.2} s){}",
                    if direct { "O_DIRECT" } else { "cached" },
                    size >> 10,
                    depth,
                    bytes as f64 / seconds / 1e6,
                    bytes / size,
                    failed.map(|reason| format!("; stopped: {reason}")).unwrap_or_default()
                );
            }
        }
    }
    println!("readbench: done");
}

/// `readbench cache [file]`: how much of a file the system's page cache keeps. For each size, a
/// region of the file no earlier size read is read through the cache whole, then four 256 MiB
/// samples of it (its start, quarter, half and end) again: a sample the cache kept reads at its
/// speed (some 3.8 GB/s), one it dropped at the storage's (some 2 GB/s).
fn cache(path: &str) {
    let file = match open(path, false) {
        Ok(file) => Arc::new(file),
        Err(error) => return println!("readbench: {path}: {error}"),
    };
    let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    println!("readbench: the page cache over {path}, {} MiB", length / MIB);
    let mut start = 0u64;
    for gib in [1u64, 2, 4] {
        let size = gib * 1024 * MIB;
        if start + size > length {
            println!("cache: {gib} GiB does not fit in what is left of the file");
            break;
        }
        let (bytes, seconds) = case(&file, start, size, 16 * MIB, 8);
        let first = bytes as f64 / seconds / 1e6;
        let samples = [0u64, size / 4, size / 2, size - 256 * MIB]
            .map(|at| {
                let (bytes, seconds) = case(&file, start + at / MIB * MIB, 256 * MIB, 16 * MIB, 8);
                format!("{:.0}", bytes as f64 / seconds / 1e6)
            })
            .join(", ");
        println!("cache: {gib} GiB read once at {first:.0} MB/s; again at its start, quarter, half and end: {samples} MB/s");
        start += size;
    }
    println!("readbench: done");
}

fn open(path: &str, direct: bool) -> std::io::Result<File> {
    OpenOptions::new().read(true).custom_flags(if direct { O_DIRECT } else { 0 }).open(path)
}

/// Every two seconds for `seconds`, 128 MiB of a region not read before, in reads of 1 MiB, eight
/// in flight; the MB/s of each, beside what else runs. Started from [`ARGUMENTS`], it stops once
/// that file is gone.
fn watch(seconds: u64, path: &str, from_file: bool) {
    let file = match open(path, false) {
        Ok(file) => Arc::new(file),
        Err(error) => return println!("readbench: {path}: {error}"),
    };
    let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    let began = Instant::now();
    // From a place the clock picks, so runs read different regions.
    let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_secs()).unwrap_or(0);
    let mut start = (clock * 977 * MIB) % (length - 256 * MIB) / MIB * MIB;
    while began.elapsed().as_secs() < seconds && (!from_file || std::path::Path::new(ARGUMENTS).exists()) {
        let (bytes, taken) = case(&file, start, 128 * MIB, MIB, 8);
        println!("watch {:>4.0} s: {:>6.0} MB/s", began.elapsed().as_secs_f64(), bytes as f64 / taken / 1e6);
        start = (start + 256 * MIB) % (length - 256 * MIB);
        std::thread::sleep(Duration::from_secs(2));
    }
    println!("readbench: done");
}

fn main() {
    let mut arguments = std::env::args().collect::<Vec<_>>();
    let from_file = arguments.len() < 2;
    if from_file {
        if let Ok(text) = std::fs::read_to_string(ARGUMENTS) {
            arguments.extend(text.split_whitespace().map(str::to_owned));
        }
    }
    if arguments.get(1).map(String::as_str) == Some("cache") {
        return cache(arguments.get(2).map(String::as_str).unwrap_or(MODEL));
    }
    if arguments.get(1).map(String::as_str) == Some("aio") {
        return aio(arguments.get(2).map(String::as_str).unwrap_or(MODEL));
    }
    if arguments.get(1).map(String::as_str) == Some("random") {
        let window = arguments.get(2).and_then(|text| text.parse::<u64>().ok()).unwrap_or(0) * MIB;
        return random(arguments.get(3).map(String::as_str).unwrap_or(MODEL), window);
    }
    if arguments.get(1).map(String::as_str) == Some("watch") {
        let seconds = arguments.get(2).and_then(|text| text.parse().ok()).unwrap_or(60);
        return watch(seconds, arguments.get(3).map(String::as_str).unwrap_or(MODEL), from_file);
    }
    let path = arguments.get(1).map(String::as_str).unwrap_or(MODEL);
    let per_case = arguments.get(2).and_then(|text| text.parse::<u64>().ok()).unwrap_or(128) * MIB;
    let length = match std::fs::metadata(path) {
        Ok(metadata) => metadata.len(),
        Err(error) => return println!("readbench: {path}: {error}"),
    };
    println!("readbench: {path}, {} MiB; {} MiB a case, at most {} s", length / MIB, per_case / MIB, CASE_TIME.as_secs());

    let sizes = [MIB, 4 * MIB, 16 * MIB];
    let depths = [1usize, 8, 32];
    let cases = 2 * sizes.len() * depths.len();
    // Each case its own region, spread over the file, from its second GiB.
    let stride = ((length - per_case - 1024 * MIB) / cases as u64) / MIB * MIB;
    let mut index = 0u64;
    for direct in [false, true] {
        let file = match open(path, direct) {
            Ok(file) => Arc::new(file),
            Err(error) => {
                println!("{}: cannot open: {error}", if direct { "O_DIRECT" } else { "cached" });
                index += (sizes.len() * depths.len()) as u64;
                continue;
            }
        };
        for &size in &sizes {
            for &depth in &depths {
                let start = 1024 * MIB + index * stride;
                index += 1;
                let (bytes, seconds) = case(&file, start, per_case, size, depth);
                println!(
                    "{:8} {:>3} MiB reads, {:>2} in flight: {:>7.0} MB/s ({} MiB in {:.2} s)",
                    if direct { "O_DIRECT" } else { "cached" },
                    size / MIB,
                    depth,
                    bytes as f64 / seconds / 1e6,
                    bytes / MIB,
                    seconds
                );
            }
        }
        // The last region again: what a read the cache already holds costs.
        let start = 1024 * MIB + (index - 1) * stride;
        let (bytes, seconds) = case(&file, start, per_case, 4 * MIB, 8);
        println!("{:8} again, 4 MiB reads, 8 in flight: {:>7.0} MB/s", if direct { "O_DIRECT" } else { "cached" }, bytes as f64 / seconds / 1e6);
    }
    println!("readbench: done");
}
