//! The title heap, in place of the platform's (PS5_PayloadSDK's `platform/src/heap.c`, whose
//! `ps5platform/heap.h` functions these are): dlmalloc's mspaces (the platform's `mspace.c`) as
//! its arenas, a thread allocating from the one it was given at its first allocation, over
//! segments of direct memory mapped here for them in one reserved range. The platform's malloc and
//! the rest (its `heap_wrap.c`, under the RADV recipe's `--wrap`) call these, and dlmalloc calls
//! [`ps5p_heap_map`] and [`ps5p_heap_unmap`] for its segments; nothing links the platform's
//! `heap.o`, every one of whose functions is here.
//!
//! The platform's heap maps segments of 16 MiB or more, adjacent wherever they fall so (dlmalloc
//! then joins them into one), in a table of 1024, over eight arenas; dlmalloc returns a segment
//! only once nothing in it is live. After a model's load and its kernels' tuning, with segments of
//! 4 MiB, the heap kept 2 GiB of direct memory for 0.65 GiB of blocks (2026-12-13), memory the
//! GPU's allocations then could not have, and the load was refused 0.5 GiB short. Here a segment is
//! 1 MiB and never adjacent to another (a unit's gap between), so dlmalloc never joins two and a
//! segment goes back as soon as its last block does; a block of 1 MiB or more is a mapping of its
//! own, returned at its free; there are four arenas, which the memory watch trims ([`heap_trim`]);
//! and the table holds 16384 segments. Their direct memory comes from the top of the pool
//! (`direct`). The bytes the blocks hold are counted, by size.
//!
//! Nothing here allocates: these are the allocator, under Rust's own as under C's.

use core::ffi::{c_int, c_void};
use core::sync::atomic::{AtomicPtr, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, Once};

unsafe extern "C" {
    // dlmalloc's (the platform's `mspace.c`).
    fn create_mspace(capacity: usize, locked: c_int) -> *mut c_void;
    fn mspace_malloc(space: *mut c_void, bytes: usize) -> *mut c_void;
    fn mspace_calloc(space: *mut c_void, count: usize, bytes: usize) -> *mut c_void;
    fn mspace_memalign(space: *mut c_void, alignment: usize, bytes: usize) -> *mut c_void;
    fn mspace_realloc(space: *mut c_void, block: *mut c_void, bytes: usize) -> *mut c_void;
    fn mspace_free(space: *mut c_void, block: *mut c_void);
    fn mspace_usable_size(block: *const c_void) -> usize;
    fn mspace_mallopt(parameter: c_int, value: c_int) -> c_int;
    fn mspace_trim(space: *mut c_void, pad: usize) -> c_int;
    // The platform's placement (its `placement.c`): a range reserved at or near `hint`, outside the
    // GPU's window.
    fn ps5p_reserve_placed(bytes: usize, hint: usize, alignment: usize, no_place: c_int, address: *mut *mut c_void) -> c_int;
    // libkernel's: 0, or an `SCE_KERNEL_ERROR_*`.
    fn sceKernelGetDirectMemorySize() -> i64;
    fn sceKernelMapDirectMemory(address: *mut *mut c_void, length: usize, protection: c_int, flags: c_int, physical: i64, alignment: usize) -> c_int;
    fn sceKernelMunmap(address: *mut c_void, length: usize) -> c_int;
    fn sceKernelReserveVirtualRange(address: *mut *mut c_void, length: usize, flags: c_int, alignment: usize) -> c_int;
    fn sceKernelReleaseDirectMemory(physical: i64, length: usize) -> c_int;
}

/// Direct memory's unit, which every segment's length and place are whole multiples of.
const UNIT: usize = 64 << 10;
/// The console's page, under which an unmapped segment's range is reserved again.
const PAGE: usize = 16 << 10;
/// `ps5platform/heap.h`'s `PS5_HEAP_HINT` and `PS5_HEAP_RANGE`: where the range is reserved, and
/// its most (a console with less room gets half, down to 1 GiB).
const HINT: usize = 0x20_0000_0000;
const RANGE: usize = 16 << 30;
/// `ps5platform/kernel.h`'s CPU memory type, CPU read and write, and fixed placement.
const CPU: c_int = 12;
const READ_WRITE: c_int = 0x01 | 0x02;
const FIXED: c_int = 0x10;
/// dlmalloc's failure from its `MMAP`.
const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;

/// dlmalloc's `M_GRANULARITY` and `M_MMAP_THRESHOLD`, and the values set here.
const GRANULARITY: c_int = -2;
const MMAP_THRESHOLD: c_int = -3;
const SEGMENT: c_int = 1 << 20;
const OWN_MAPPING_FROM: c_int = 1 << 20;
const ARENAS: usize = 4;
const SEGMENTS: usize = 16384;

#[derive(Clone, Copy)]
struct Segment {
    offset: usize,
    bytes: usize,
    physical: i64,
}

/// The segments mapped, by offset in the range.
struct Table {
    count: usize,
    list: [Segment; SEGMENTS],
}

fn table() -> std::sync::MutexGuard<'static, Table> {
    static TABLE: Mutex<Table> = Mutex::new(Table { count: 0, list: [Segment { offset: 0, bytes: 0, physical: 0 }; SEGMENTS] });
    TABLE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

static RANGE_BASE: AtomicUsize = AtomicUsize::new(0);
static RANGE_BYTES: AtomicUsize = AtomicUsize::new(0);
/// 0 none, 1 ready, 2 refused.
static RANGE_STATE: AtomicU8 = AtomicU8::new(0);
static RANGE_ONCE: Once = Once::new();
static MAPPED: AtomicUsize = AtomicUsize::new(0);
static MAPPED_PEAK: AtomicUsize = AtomicUsize::new(0);
static FALLBACKS: AtomicU64 = AtomicU64::new(0);

/// The range and dlmalloc's settings, once, before the first arena.
fn ready() -> bool {
    RANGE_ONCE.call_once(|| {
        // SAFETY: dlmalloc's own settings, before any arena maps a segment.
        unsafe {
            mspace_mallopt(GRANULARITY, SEGMENT);
            mspace_mallopt(MMAP_THRESHOLD, OWN_MAPPING_FROM);
        }
        let mut bytes = RANGE;
        while bytes >= 1 << 30 {
            let mut address = core::ptr::null_mut();
            // SAFETY: an output this frame owns.
            if unsafe { ps5p_reserve_placed(bytes, HINT, UNIT, -1, &mut address) } == 0 {
                RANGE_BASE.store(address as usize, Ordering::Relaxed);
                RANGE_BYTES.store(bytes, Ordering::Relaxed);
                RANGE_STATE.store(1, Ordering::Release);
                return;
            }
            bytes /= 2;
        }
        RANGE_STATE.store(2, Ordering::Release);
    });
    RANGE_STATE.load(Ordering::Acquire) == 1
}

static ARENA: [AtomicPtr<c_void>; ARENAS] = [const { AtomicPtr::new(core::ptr::null_mut()) }; ARENAS];
static MADE: [Once; ARENAS] = [const { Once::new() }; ARENAS];
static NEXT: AtomicUsize = AtomicUsize::new(0);
static KEY: AtomicUsize = AtomicUsize::new(0);
static KEY_ONCE: Once = Once::new();

/// Arena `index`, made at its first use; null where dlmalloc could not make it.
fn made(index: usize) -> *mut c_void {
    MADE[index].call_once(|| {
        // SAFETY: a new locked mspace, its first segment from `ps5p_heap_map`.
        ARENA[index].store(unsafe { create_mspace(0, 1) }, Ordering::Release);
    });
    ARENA[index].load(Ordering::Acquire)
}

/// The calling thread's arena (the key's value is its index and one), given round robin at the
/// thread's first allocation; the first where its own could not be made; null without a range.
fn arena() -> *mut c_void {
    if !ready() {
        return core::ptr::null_mut();
    }
    KEY_ONCE.call_once(|| {
        let mut key: libc::pthread_key_t = 0;
        // SAFETY: an output this frame owns; no destructor.
        unsafe { libc::pthread_key_create(&mut key, None) };
        KEY.store(key as usize, Ordering::Release);
    });
    let key = KEY.load(Ordering::Acquire) as libc::pthread_key_t;
    // SAFETY: the key made above.
    let mut slot = unsafe { libc::pthread_getspecific(key) } as usize;
    if slot == 0 {
        slot = NEXT.fetch_add(1, Ordering::Relaxed) % ARENAS + 1;
        // SAFETY: the key made above, a value that is no pointer.
        unsafe { libc::pthread_setspecific(key, slot as *const c_void) };
    }
    match made(slot - 1) {
        space if space.is_null() && slot != 1 => made(0),
        space => space,
    }
}

/// An arena to name in a free or a realloc: each block records its own (dlmalloc's `FOOTERS`),
/// which is the one that frees or resizes it.
fn any_arena() -> *mut c_void {
    made(0)
}

// ------------------------------------------------------------------------------ counting

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// The blocks by usable size (bucket `n` holds the blocks of 2^n bytes up to 2^(n+1)): how many
/// there are now, the bytes they hold now, and the most bytes each bucket has held.
const SIZES: usize = 40;
static COUNT: [AtomicUsize; SIZES] = [const { AtomicUsize::new(0) }; SIZES];
static BYTES: [AtomicUsize; SIZES] = [const { AtomicUsize::new(0) }; SIZES];
static BYTES_PEAK: [AtomicUsize; SIZES] = [const { AtomicUsize::new(0) }; SIZES];

fn bucket(bytes: usize) -> usize {
    (usize::BITS - 1 - bytes.max(1).leading_zeros()).min(SIZES as u32 - 1) as usize
}

/// The least block whose call site is recorded (`allocator`'s sites, beside Rust's blocks of their
/// own), and the blocks so recorded, by address: none allocates.
const SITED_FROM: usize = 1 << 20;
const SITED: usize = 4096;

struct Sited {
    blocks: [(usize, u16); SITED],
}

fn sited() -> std::sync::MutexGuard<'static, Sited> {
    static SITED_BLOCKS: Mutex<Sited> = Mutex::new(Sited { blocks: [(0, 0); SITED] });
    SITED_BLOCKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn held(block: *mut c_void) -> *mut c_void {
    if !block.is_null() {
        // SAFETY: a live block of the heap's.
        let bytes = unsafe { mspace_usable_size(block) };
        let now = LIVE.fetch_add(bytes, Ordering::Relaxed) + bytes;
        PEAK.fetch_max(now, Ordering::Relaxed);
        let bucket = bucket(bytes);
        COUNT[bucket].fetch_add(1, Ordering::Relaxed);
        let now = BYTES[bucket].fetch_add(bytes, Ordering::Relaxed) + bytes;
        BYTES_PEAK[bucket].fetch_max(now, Ordering::Relaxed);
        if bytes >= SITED_FROM {
            let site = crate::allocator::call_site(bytes);
            if let Some(slot) = sited().blocks.iter_mut().find(|(at, _)| *at == 0) {
                *slot = (block as usize, site);
            } else {
                crate::allocator::site_freed(site, bytes);
            }
        }
    }
    block
}

fn released(block: *mut c_void, bytes: usize) {
    LIVE.fetch_sub(bytes, Ordering::Relaxed);
    let bucket = bucket(bytes);
    COUNT[bucket].fetch_sub(1, Ordering::Relaxed);
    BYTES[bucket].fetch_sub(bytes, Ordering::Relaxed);
    if bytes >= SITED_FROM {
        let site = sited().blocks.iter_mut().find(|(at, _)| *at == block as usize).map(|slot| core::mem::replace(slot, (0, 0)).1);
        if let Some(site) = site {
            crate::allocator::site_freed(site, bytes);
        }
    }
}

/// The bytes the heap's blocks hold now and at most (their usable sizes).
pub fn heap_live() -> (usize, usize) {
    (LIVE.load(Ordering::Relaxed), PEAK.load(Ordering::Relaxed))
}

/// The heap's blocks by size where a size has held `least` bytes or more at once: each bucket's
/// least size, its blocks now, and the bytes they hold now and at most.
pub fn heap_sizes(least: usize) -> Vec<(usize, usize, usize, usize)> {
    (0..SIZES)
        .filter(|&bucket| BYTES_PEAK[bucket].load(Ordering::Relaxed) >= least)
        .map(|bucket| (1usize << bucket, COUNT[bucket].load(Ordering::Relaxed), BYTES[bucket].load(Ordering::Relaxed), BYTES_PEAK[bucket].load(Ordering::Relaxed)))
        .collect()
}

/// Every arena's free segments back to the system (dlmalloc checks for them only now and then).
pub fn heap_trim() {
    for arena in &ARENA {
        let space = arena.load(Ordering::Acquire);
        if !space.is_null() {
            // SAFETY: an arena of the heap's, which takes its own lock.
            unsafe { mspace_trim(space, 0) };
        }
    }
}

// --------------------------------------------------------------------- ps5platform/heap.h

#[unsafe(no_mangle)]
pub extern "C" fn ps5_heap_malloc(bytes: usize) -> *mut c_void {
    match arena() {
        space if space.is_null() => space,
        // SAFETY: an arena of the heap's.
        space => held(unsafe { mspace_malloc(space, bytes) }),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ps5_heap_calloc(count: usize, bytes: usize) -> *mut c_void {
    match arena() {
        space if space.is_null() => space,
        // SAFETY: an arena of the heap's.
        space => held(unsafe { mspace_calloc(space, count, bytes) }),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ps5_heap_memalign(alignment: usize, bytes: usize) -> *mut c_void {
    match arena() {
        space if space.is_null() => space,
        // SAFETY: an arena of the heap's.
        space => held(unsafe { mspace_memalign(space, alignment, bytes) }),
    }
}

/// # Safety
///
/// `block` is null or a live block of the heap's.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_heap_realloc(block: *mut c_void, bytes: usize) -> *mut c_void {
    if block.is_null() {
        return ps5_heap_malloc(bytes);
    }
    // SAFETY: a live block of the heap's.
    let before = unsafe { mspace_usable_size(block) };
    // SAFETY: as above; its own arena resizes it.
    let moved = unsafe { mspace_realloc(any_arena(), block, bytes) };
    if !moved.is_null() {
        released(block, before);
        held(moved);
    }
    moved
}

/// # Safety
///
/// `block` is null or a live block of the heap's.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_heap_free(block: *mut c_void) {
    if !block.is_null() {
        // SAFETY: a live block of the heap's; its own arena frees it.
        unsafe {
            released(block, mspace_usable_size(block));
            mspace_free(any_arena(), block);
        }
    }
}

/// # Safety
///
/// `block` is null or a live block of the heap's.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_heap_usable_size(block: *const c_void) -> usize {
    match block.is_null() {
        true => 0,
        // SAFETY: a live block of the heap's.
        false => unsafe { mspace_usable_size(block) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ps5_heap_owns(block: *const c_void) -> bool {
    RANGE_STATE.load(Ordering::Acquire) == 1 && (block as usize).wrapping_sub(RANGE_BASE.load(Ordering::Relaxed)) < RANGE_BYTES.load(Ordering::Relaxed)
}

/// `struct ps5_heap_stats`.
#[repr(C)]
pub struct HeapStats {
    range_base: usize,
    range_bytes: usize,
    mapped_bytes: usize,
    peak_bytes: usize,
    segments: u32,
    libc_fallbacks: u64,
    arenas: u32,
}

/// # Safety
///
/// `stats` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_heap_stats(stats: *mut HeapStats) {
    let ready = RANGE_STATE.load(Ordering::Acquire) == 1;
    // Read without the table's lock: a report, not a decision.
    let segments = ready.then(|| table().count).unwrap_or(0);
    let figures = HeapStats {
        range_base: if ready { RANGE_BASE.load(Ordering::Relaxed) } else { 0 },
        range_bytes: if ready { RANGE_BYTES.load(Ordering::Relaxed) } else { 0 },
        mapped_bytes: MAPPED.load(Ordering::Relaxed),
        peak_bytes: MAPPED_PEAK.load(Ordering::Relaxed),
        segments: segments as u32,
        libc_fallbacks: FALLBACKS.load(Ordering::Relaxed),
        arenas: ARENA.iter().filter(|arena| !arena.load(Ordering::Acquire).is_null()).count() as u32,
    };
    // SAFETY: the caller's output.
    unsafe { stats.write(figures) };
}

#[unsafe(no_mangle)]
pub extern "C" fn ps5p_heap_count_fallback() {
    FALLBACKS.fetch_add(1, Ordering::Relaxed);
}

/// dlmalloc's `MMAP`: `bytes` of direct memory mapped in the range, a unit apart from every other
/// segment, first fit; `MAP_FAILED` where none is.
#[unsafe(no_mangle)]
pub extern "C" fn ps5p_heap_map(bytes: usize) -> *mut c_void {
    if !ready() {
        return MAP_FAILED;
    }
    let Some(bytes) = bytes.checked_next_multiple_of(UNIT).filter(|&bytes| bytes > 0) else {
        return MAP_FAILED;
    };
    let (base, range) = (RANGE_BASE.load(Ordering::Relaxed), RANGE_BYTES.load(Ordering::Relaxed));
    let mut guard = table();
    let table = &mut *guard;
    if table.count == SEGMENTS {
        return MAP_FAILED;
    }
    // The first place with room for the segment and a unit after it before the next one; the
    // first segment of all at the range's start, every other a unit past the one before.
    let (mut slot, mut offset) = (0, 0);
    while slot < table.count {
        let next = table.list[slot];
        if next.offset >= offset + bytes + UNIT {
            break;
        }
        offset = next.offset + next.bytes + UNIT;
        slot += 1;
    }
    if offset > range || range - offset < bytes {
        return MAP_FAILED;
    }
    let mut physical = 0i64;
    // SAFETY: an output this frame owns; the pool's whole range, from the top (`direct`).
    if unsafe { crate::direct::ps5_title_direct_high(0, sceKernelGetDirectMemorySize(), bytes, UNIT, CPU, &mut physical) } != 0 {
        return MAP_FAILED;
    }
    let at = (base + offset) as *mut c_void;
    let mut mapped = at;
    // SAFETY: the direct memory just allocated, at its place in the range this heap reserved.
    if unsafe { sceKernelMapDirectMemory(&mut mapped, bytes, READ_WRITE, FIXED, physical, UNIT) } != 0 || mapped != at {
        // SAFETY: the direct memory just allocated, unused.
        unsafe { sceKernelReleaseDirectMemory(physical, bytes) };
        return MAP_FAILED;
    }
    table.list.copy_within(slot..table.count, slot + 1);
    table.list[slot] = Segment { offset, bytes, physical };
    table.count += 1;
    let now = MAPPED.fetch_add(bytes, Ordering::Relaxed) + bytes;
    MAPPED_PEAK.fetch_max(now, Ordering::Relaxed);
    at
}

/// dlmalloc's `MUNMAP`: the segments that tile `bytes` from `address` unmapped, their range
/// reserved again and their direct memory released; -1 (nothing returned) where they do not.
#[unsafe(no_mangle)]
pub extern "C" fn ps5p_heap_unmap(address: *mut c_void, bytes: usize) -> c_int {
    let base = RANGE_BASE.load(Ordering::Relaxed);
    let Some(offset) = (address as usize).checked_sub(base) else {
        return -1;
    };
    let mut guard = table();
    let table = &mut *guard;
    let first = table.list[..table.count].partition_point(|segment| segment.offset < offset);
    if first == table.count || table.list[first].offset != offset {
        return -1;
    }
    let (mut last, mut covered) = (first, 0);
    while last < table.count && covered < bytes && table.list[last].offset == offset + covered {
        covered += table.list[last].bytes;
        last += 1;
    }
    if covered != bytes {
        return -1;
    }
    for segment in &table.list[first..last] {
        let mut at = (base + segment.offset) as *mut c_void;
        // SAFETY: a segment of this heap's, which dlmalloc no longer uses; its range kept reserved.
        unsafe {
            sceKernelMunmap(at, segment.bytes);
            sceKernelReserveVirtualRange(&mut at, segment.bytes, FIXED, PAGE);
            sceKernelReleaseDirectMemory(segment.physical, segment.bytes);
        }
        MAPPED.fetch_sub(segment.bytes, Ordering::Relaxed);
    }
    table.list.copy_within(last..table.count, first);
    table.count -= last - first;
    0
}
