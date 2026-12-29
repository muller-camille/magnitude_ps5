//! The service as a title: the home screen's splash gives way as it starts, and a title may not
//! exit, so when the service returns the title stays open, idle, until it is closed from the PS
//! menu.

use std::ffi::c_int;

extern "C" {
    fn sceSystemServiceHideSplashScreen() -> c_int;
    fn sceKernelUsleep(microseconds: u32) -> c_int;
    fn sceKernelDebugOutText(channel: c_int, text: *const std::ffi::c_char) -> c_int;
    fn sceKernelAvailableFlexibleMemorySize(size: *mut usize) -> c_int;
    fn sceKernelGetDirectMemorySize() -> i64;
    fn sceKernelAvailableDirectMemorySize(start: i64, end: i64, alignment: usize, physical: *mut i64, available: *mut usize) -> c_int;
    fn sceKernelAllocateDirectMemory(start: i64, end: i64, length: usize, alignment: usize, kind: c_int, physical: *mut i64) -> c_int;
    fn sceKernelMapDirectMemory(address: *mut *mut std::ffi::c_void, length: usize, protection: c_int, flags: c_int, physical: i64, alignment: usize) -> c_int;
    fn sceKernelMunmap(address: *mut std::ffi::c_void, length: usize) -> c_int;
    fn sceKernelReleaseDirectMemory(physical: i64, length: usize) -> c_int;
    // The title heap's (`ps5platform/heap.h`'s, which ps5-title-rt gives), which serves malloc from
    // direct memory.
    fn ps5_heap_stats(stats: *mut HeapStats);
}

// RADV's buffers (`patches/radv-ps5-heap-usage.patch`, `radv-ps5-usage-census.patch`): their bytes
// by domain, and by the priority each was made with (`RADV_BO_PRIORITY_*`, what it is for: the
// application's up to 28, query pools 29, descriptors, upload buffers and fences 30, shaders,
// scratch and command streams 31), with how many and the largest made.
unsafe extern "C" {
    static radv_ps5_allocated_vram_bytes: u64;
    static radv_ps5_allocated_gtt_bytes: u64;
    static radv_ps5_priority_bytes: [u64; 32];
    static radv_ps5_priority_count: [u64; 32];
    static radv_ps5_priority_largest: [u64; 32];
}

/// `struct ps5_heap_stats`.
#[repr(C)]
#[derive(Default)]
struct HeapStats {
    range_base: usize,
    range_bytes: usize,
    mapped_bytes: usize,
    peak_bytes: usize,
    segments: u32,
    libc_fallbacks: u64,
    arenas: u32,
}

/// ps5-title-rt's: blocks of 256 KiB or more are direct memory of their own, which a free returns
/// to the system, rather than the heap's to keep; it counts what Rust holds.
#[global_allocator]
static ALLOCATOR: ps5_title_rt::Allocator = ps5_title_rt::Allocator;

/// The service's arguments (`cli/launch.rs`: `serve.args` in the installation, or its defaults),
/// and where a new one is dropped: the installation is the title's own, which the console's FTP
/// server and shell may not write, but for `logs/`.
const SERVE_ARGS: &str = "/data/Magnitude/serve.args";
const SERVE_ARGS_DROPPED: &str = "/data/Magnitude/logs/serve.args";

/// A `serve.args` dropped in `logs/` put in its place before the service reads it; an empty one
/// removes it, back to the defaults.
fn install_serve_args() {
    let dropped = std::path::Path::new(SERVE_ARGS_DROPPED);
    let Ok(metadata) = std::fs::metadata(dropped) else {
        return;
    };
    let installed = match metadata.len() {
        0 => std::fs::remove_file(dropped).and_then(|()| match std::fs::remove_file(SERVE_ARGS) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        }),
        _ => std::fs::rename(dropped, SERVE_ARGS),
    };
    match installed {
        Ok(()) if metadata.len() == 0 => say("serve.args removed: the service's defaults"),
        Ok(()) => say(&format!("{SERVE_ARGS} installed from {SERVE_ARGS_DROPPED}")),
        Err(error) => say(&format!("{SERVE_ARGS_DROPPED} not installed: {error}")),
    }
}

/// The engine's expert usage record, and the file whose presence asks for it.
const ROUTE_STATS: &str = "/data/Magnitude/logs/route-stats.bin";
const ROUTE_STATS_FLAG: &str = "/data/Magnitude/logs/route-stats.on";

/// Every 15 seconds, the title's free flexible memory (where thread stacks and `mmap` come from,
/// 448 MiB in all), its free direct memory (in all, in how many runs, and the largest), what the
/// title heap holds of it, what Rust holds (of the heap and in blocks of their own) and seismic's
/// maps of their own, and its open descriptors, on the kernel log: a start that stalls shows
/// whether one ran out.
fn watch_memory() {
    let watcher = std::thread::Builder::new().name("memory watch".into()).spawn(|| loop {
        let mut flexible = 0usize;
        // SAFETY: outputs this frame owns.
        unsafe { sceKernelAvailableFlexibleMemorySize(&mut flexible) };
        let total = unsafe { sceKernelGetDirectMemorySize() };
        // Every free run of direct memory, each the largest in a part not yet searched.
        let (mut free, mut largest, mut runs) = (0usize, 0usize, 0usize);
        let mut unsearched = vec![(0i64, total)];
        while let Some((start, end)) = unsearched.pop() {
            let (mut physical, mut size) = (0i64, 0usize);
            if start >= end || runs == 1024 || unsafe { sceKernelAvailableDirectMemorySize(start, end, 64 << 10, &mut physical, &mut size) } != 0 || size == 0 {
                continue;
            }
            (free, largest, runs) = (free + size, largest.max(size), runs + 1);
            unsearched.extend([(start, physical), (physical + size as i64, end)]);
        }
        let mut heap = HeapStats::default();
        unsafe { ps5_heap_stats(&mut heap) };
        let (heap_live, heap_live_peak) = ps5_title_rt::heap_live();
        say(&format!(
            "memory: flexible {} MiB free; direct {} MiB free in {runs} runs, the largest {} MiB; heap {} MiB mapped in {} segments (peak {} MiB, {} arenas), its blocks {} MiB (peak {} MiB), {} blocks from libc's own heap",
            flexible >> 20,
            free >> 20,
            largest >> 20,
            heap.mapped_bytes >> 20,
            heap.segments,
            heap.peak_bytes >> 20,
            heap.arenas,
            heap_live >> 20,
            heap_live_peak >> 20,
            heap.libc_fallbacks
        ));
        // The heap's blocks by size, where a size has held 16 MiB or more: how many, MiB now/at most.
        let sizes = ps5_title_rt::heap_sizes(16 << 20)
            .into_iter()
            .map(|(size, count, now, peak)| format!("{}: {count} {}/{}", size_name(size), now >> 20, peak >> 20))
            .collect::<Vec<_>>()
            .join(", ");
        say(&format!("memory: the heap's blocks by size, count MiB now/at most: {sizes}"));
        let rust = ps5_title_rt::allocator_figures();
        let (maps, maps_peak, map_count) = seismic_memory::title_direct_blocks();
        say(&format!(
            "memory: Rust holds {} MiB (peak {} MiB), {} MiB in {} blocks of their own (peak {} MiB); seismic's maps of their own {} MiB in {map_count} (peak {} MiB)",
            rust.live >> 20,
            rust.peak >> 20,
            rust.direct >> 20,
            rust.blocks,
            rust.direct_peak >> 20,
            maps >> 20,
            maps_peak >> 20
        ));
        // Rust's blocks by size, where a size has held 16 MiB or more: what the heap's peak is made of.
        let sizes = rust
            .by_size
            .iter()
            .enumerate()
            .filter(|(_, (_, peak))| *peak >= 16 << 20)
            .map(|(bucket, (now, peak))| format!("{}: {}/{}", size_name(1 << bucket), now >> 20, peak >> 20))
            .collect::<Vec<_>>()
            .join(", ");
        say(&format!("memory: Rust's blocks by size, MiB now/at most: {sizes}"));
        // RADV's buffers, the application's and its own, and what the title's direct memory holds
        // beside them, the heap and Rust's blocks of their own: the rest is stacks, code and data
        // no count covers.
        // SAFETY: RADV writes these atomically; a torn read here only misreports a figure.
        let (vram, gtt, by_priority) = unsafe {
            let read = |value: *const u64| std::ptr::read_volatile(value);
            let by_priority = (0..32)
                .map(|priority| {
                    (
                        read(std::ptr::addr_of!(radv_ps5_priority_bytes).cast::<u64>().add(priority)),
                        read(std::ptr::addr_of!(radv_ps5_priority_count).cast::<u64>().add(priority)),
                        read(std::ptr::addr_of!(radv_ps5_priority_largest).cast::<u64>().add(priority)),
                    )
                })
                .collect::<Vec<_>>();
            (read(std::ptr::addr_of!(radv_ps5_allocated_vram_bytes)), read(std::ptr::addr_of!(radv_ps5_allocated_gtt_bytes)), by_priority)
        };
        let priorities = by_priority
            .iter()
            .enumerate()
            .filter(|(_, (bytes, _, _))| *bytes > 0)
            .map(|(priority, (bytes, count, largest))| format!("{priority}: {} MiB in {count} (largest {} MiB)", bytes >> 20, largest >> 20))
            .collect::<Vec<_>>()
            .join(", ");
        let held = (vram + gtt) as usize + heap.mapped_bytes + rust.direct;
        say(&format!(
            "memory: RADV's buffers {} MiB ({} MiB device-local, {} MiB shared), by priority {priorities}; beside the heap and Rust's own blocks, {} MiB of the direct memory held is the rest",
            (vram + gtt) >> 20,
            vram >> 20,
            gtt >> 20,
            (total as usize).saturating_sub(free).saturating_sub(held) >> 20
        ));
        // Where Rust's blocks of their own came from, the sites that held the most first (return
        // addresses, for the symbol file).
        for site in ps5_title_rt::allocator_call_sites(8) {
            say(&format!("memory: site {site}"));
        }
        // The sites holding the most now: what the steady state is made of.
        for site in ps5_title_rt::allocator_call_sites_by(12, true) {
            say(&format!("memory: held site {site}"));
        }
        say(&format!("descriptors: {}", ps5_title_rt::descriptor_census()));
        // The heap's empty segments back to the system, for the GPU's allocations.
        ps5_title_rt::heap_trim();
        std::thread::sleep(std::time::Duration::from_secs(15));
    });
    if let Err(error) = watcher {
        say(&format!("memory watch: no thread ({error})"));
    }
}

/// Once, as the title starts: how fast it reads a model file under `/data`, in reads of 1 and
/// 16 MiB, eight in flight, from regions of the file no other case read (T5's question: the engine
/// streamed experts at 107 MB/s in the title, where a payload read the same file at 2 GB/s,
/// 2026-12-13).
fn check_storage() {
    const FILE: &str = "/data/Magnitude/models/Qwen4-35B-A3B-GGUF/UD-Q3_K_XL/Qwen4-35B-A3B-UD-Q3_K_XL-00001-of-00002.gguf";
    const MIB: u64 = 1 << 20;
    let checker = std::thread::Builder::new().name("storage check".into()).spawn(|| {
        use std::os::unix::fs::FileExt;
        let file = match std::fs::File::open(FILE) {
            Ok(file) => std::sync::Arc::new(file),
            Err(error) => return say(&format!("storage check: {FILE}: {error}")),
        };
        let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        for (case, size) in [(0u64, MIB), (1, 16 * MIB)] {
            let (total, depth) = (256 * MIB, 8);
            let start = (length / 4) * (1 + case) / MIB * MIB;
            let next = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let began = std::time::Instant::now();
            let readers = (0..depth)
                .map(|_| {
                    let (file, next) = (std::sync::Arc::clone(&file), std::sync::Arc::clone(&next));
                    std::thread::spawn(move || {
                        let mut buffer = vec![0u8; size as usize];
                        let mut read = 0u64;
                        loop {
                            let offset = next.fetch_add(size, std::sync::atomic::Ordering::Relaxed);
                            if offset >= total || file.read_at(&mut buffer, start + offset).is_err() {
                                return read;
                            }
                            read += size;
                        }
                    })
                })
                .collect::<Vec<_>>();
            let read: u64 = readers.into_iter().map(|reader| reader.join().unwrap_or(0)).sum();
            let seconds = began.elapsed().as_secs_f64();
            say(&format!(
                "storage check: {} MiB reads, {depth} in flight: {:.0} MB/s ({} MiB in {seconds:.2} s)",
                size / MIB,
                read as f64 / seconds / 1e6,
                read / MIB
            ));
        }
        // Into direct memory mapped for the CPU alone, and for the CPU and the GPU as RADV maps
        // device memory (the expert bank's records, which the engine's reads land in): 1 MiB
        // reads, eight in flight, each into a slot of its own; and the CPU's own stores into each.
        for (case, (name, protection)) in [("CPU", 0x03), ("CPU and GPU", 0x33)].into_iter().enumerate() {
            let Some(mapping) = DirectMapping::new(64 * MIB as usize, protection) else {
                say(&format!("storage check: no direct memory mapped for the {name}"));
                continue;
            };
            let began = std::time::Instant::now();
            for _ in 0..4 {
                // SAFETY: the mapping's own bytes.
                unsafe { std::ptr::write_bytes(mapping.at, 0x5a, mapping.bytes) };
            }
            let stores = 4.0 * mapping.bytes as f64 / began.elapsed().as_secs_f64() / 1e6;
            let start = (length / 8) * (5 + case as u64) / MIB * MIB;
            let next = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let total = 256 * MIB;
            let began = std::time::Instant::now();
            let readers = (0..8usize)
                .map(|slot| {
                    let (file, next) = (std::sync::Arc::clone(&file), std::sync::Arc::clone(&next));
                    let at = mapping.at as usize + slot * MIB as usize;
                    std::thread::spawn(move || {
                        // SAFETY: this reader's own 1 MiB of the mapping, which outlives the readers.
                        let buffer = unsafe { std::slice::from_raw_parts_mut(at as *mut u8, MIB as usize) };
                        let mut read = 0u64;
                        loop {
                            let offset = next.fetch_add(MIB, std::sync::atomic::Ordering::Relaxed);
                            if offset >= total {
                                return read;
                            }
                            match file.read_at(buffer, start + offset) {
                                Ok(bytes) if bytes > 0 => read += bytes as u64,
                                Ok(_) => return read,
                                Err(error) => {
                                    say(&format!("storage check: a read into a direct mapping failed: {error}"));
                                    return read;
                                }
                            }
                        }
                    })
                })
                .collect::<Vec<_>>();
            let read: u64 = readers.into_iter().map(|reader| reader.join().unwrap_or(0)).sum();
            let seconds = began.elapsed().as_secs_f64();
            say(&format!(
                "storage check: into memory mapped for the {name}: 1 MiB reads, 8 in flight, {:.0} MB/s; the CPU's stores {stores:.0} MB/s",
                read as f64 / seconds / 1e6
            ));
        }
    });
    if let Err(error) = checker {
        say(&format!("storage check: no thread ({error})"));
    }
}

/// Every 10 seconds: how fast the title reads 64 MiB of a model file it has not read here before
/// (1 MiB reads, eight in flight), and how many cores the title kept busy since the last (its
/// user and system time over the wall time), of those it may use. While the engine decodes, its
/// reads of the same file in the same way took 34 ms each (2026-12-13).
fn watch_reads() {
    const FILE: &str = "/data/Magnitude/models/Qwen4-35B-A3B-GGUF/UD-Q3_K_XL/Qwen4-35B-A3B-UD-Q3_K_XL-00001-of-00002.gguf";
    const MIB: u64 = 1 << 20;
    let watcher = std::thread::Builder::new().name("read watch".into()).spawn(|| {
        use std::os::unix::fs::FileExt;
        let file = match std::fs::File::open(FILE) {
            Ok(file) => std::sync::Arc::new(file),
            Err(error) => return say(&format!("read watch: {FILE}: {error}")),
        };
        let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        let cores = std::thread::available_parallelism().map(usize::from).unwrap_or(0);
        let busy = || {
            let mut usage = unsafe { std::mem::zeroed::<libc::rusage>() };
            // SAFETY: an output this frame owns.
            unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
            let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
            seconds(usage.ru_utime) + seconds(usage.ru_stime)
        };
        let mut start = length / 3 / MIB * MIB;
        let (mut cpu, mut wall) = (busy(), std::time::Instant::now());
        loop {
            std::thread::sleep(std::time::Duration::from_secs(10));
            let next = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let began = std::time::Instant::now();
            let readers = (0..8)
                .map(|_| {
                    let (file, next) = (std::sync::Arc::clone(&file), std::sync::Arc::clone(&next));
                    std::thread::spawn(move || {
                        let mut buffer = vec![0u8; MIB as usize];
                        let mut read = 0u64;
                        loop {
                            let offset = next.fetch_add(MIB, std::sync::atomic::Ordering::Relaxed);
                            match offset < 64 * MIB {
                                true => match file.read_at(&mut buffer, start + offset) {
                                    Ok(bytes) if bytes > 0 => read += bytes as u64,
                                    _ => return read,
                                },
                                false => return read,
                            }
                        }
                    })
                })
                .collect::<Vec<_>>();
            let read: u64 = readers.into_iter().map(|reader| reader.join().unwrap_or(0)).sum();
            let rate = read as f64 / began.elapsed().as_secs_f64() / 1e6;
            let (now_cpu, now_wall) = (busy(), std::time::Instant::now());
            let used = (now_cpu - cpu) / (now_wall - wall).as_secs_f64();
            (cpu, wall) = (now_cpu, now_wall);
            say(&format!("read watch: {rate:.0} MB/s; the title kept {used:.1} of {cores} cores busy"));
            start = (start + 128 * MIB) % length.saturating_sub(128 * MIB).max(1) / MIB * MIB;
        }
    });
    if let Err(error) = watcher {
        say(&format!("read watch: no thread ({error})"));
    }
}

/// Direct memory of the CPU's type, mapped with `protection` (`ps5platform/kernel.h`'s bits), for
/// the storage check; returned to the system when dropped.
struct DirectMapping {
    at: *mut u8,
    bytes: usize,
    physical: i64,
}

impl DirectMapping {
    fn new(bytes: usize, protection: c_int) -> Option<Self> {
        let mut physical = 0i64;
        // SAFETY: an output this frame owns; the pool's whole range, the CPU's type (12).
        if unsafe { sceKernelAllocateDirectMemory(0, sceKernelGetDirectMemorySize(), bytes, 64 << 10, 12, &mut physical) } != 0 {
            return None;
        }
        let mut at = std::ptr::null_mut();
        // SAFETY: the direct memory just allocated, mapped where the kernel places it.
        if unsafe { sceKernelMapDirectMemory(&mut at, bytes, protection, 0, physical, 64 << 10) } != 0 || at.is_null() {
            unsafe { sceKernelReleaseDirectMemory(physical, bytes) };
            return None;
        }
        Some(Self { at: at.cast(), bytes, physical })
    }
}

impl Drop for DirectMapping {
    fn drop(&mut self) {
        // SAFETY: this mapping's memory, which nothing uses any more.
        unsafe {
            sceKernelMunmap(self.at.cast(), self.bytes);
            sceKernelReleaseDirectMemory(self.physical, self.bytes);
        }
    }
}

/// `bytes` as a size bucket's name: 64B, 4K, 1M, 1G.
fn size_name(bytes: usize) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{}G", b >> 30),
        b if b >= 1 << 20 => format!("{}M", b >> 20),
        b if b >= 1 << 10 => format!("{}K", b >> 10),
        b => format!("{b}B"),
    }
}

/// `line` on the kernel log (klogsrv), which a title's standard error does not reach.
pub(crate) fn say(line: &str) {
    if let Ok(text) = std::ffi::CString::new(format!("[magnitude] {line}\n")) {
        // SAFETY: a NUL-terminated line.
        unsafe { sceKernelDebugOutText(0, text.as_ptr()) };
    }
}

/// The splash screen hidden (the service shows nothing of its own, and serves on the network),
/// the start on the kernel log, and a panic's message there too, before the service's own hook.
pub(crate) fn started() {
    // SAFETY: no arguments.
    unsafe { sceSystemServiceHideSplashScreen() };
    say(&format!("title started, {} start arguments", std::env::args_os().count()));
    // What `version --json` tells install.sh of a payload: a title runs no command, so the
    // installation's engine build (installation.json's nativeBuild) is read here.
    say(&format!("native build {}", magnitude_service_server::build_identity::native_build()));
    install_serve_args();
    // The engine's record of how each layer's experts are used (`MAGNITUDE_ROUTE_STATS`), while a
    // flag file beside it asks for one: what `ggufpack` lays a model's experts out by.
    if std::path::Path::new(ROUTE_STATS_FLAG).exists() {
        std::env::set_var("MAGNITUDE_ROUTE_STATS", ROUTE_STATS);
        say(&format!("expert usage recorded to {ROUTE_STATS}"));
    }
    watch_memory();
    check_storage();
    watch_reads();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        say(&format!("panic: {info}"));
        previous(info);
    }));
}

/// Called by the title's start code when main returns (PS5_Vulkan's `app_crt.cpp`), in place of
/// the exit system call, which a title may not make.
#[unsafe(no_mangle)]
pub extern "C" fn catchReturnFromMain(_status: c_int) -> ! {
    loop {
        // SAFETY: no pointers.
        unsafe { sceKernelUsleep(60_000_000) };
    }
}

// sysinfo's FreeBSD disk statistics, from libgeom and libdevstat, which no module gives a title:
// none to report. (A payload's link drops the unused code that calls them; a title's keeps every
// section, as RADV's link does.)

#[unsafe(no_mangle)]
pub extern "C" fn geom_stats_open() -> c_int {
    -1
}

#[unsafe(no_mangle)]
pub extern "C" fn geom_stats_snapshot_get() -> *mut std::ffi::c_void {
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn geom_stats_snapshot_next(_snapshot: *mut std::ffi::c_void) -> *mut std::ffi::c_void {
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn geom_stats_snapshot_reset(_snapshot: *mut std::ffi::c_void) {}

#[unsafe(no_mangle)]
pub extern "C" fn geom_stats_snapshot_free(_snapshot: *mut std::ffi::c_void) {}

#[unsafe(no_mangle)]
pub extern "C" fn devstat_getversion(_kvm: *mut std::ffi::c_void) -> c_int {
    -1
}
