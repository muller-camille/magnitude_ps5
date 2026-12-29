//! A title's Rust allocator: the system's (the platform heap, `title/link.sh`), except that a
//! block of [`DIRECT_FROM`] or more is direct memory of its own, which goes back to the system
//! when it is freed.
//!
//! The platform heap is dlmalloc in segments of 16 MiB or more over eight arenas: it returns a
//! segment only once nothing in it is live, and one small block that outlives its neighbours keeps
//! the whole segment. The service's measurement and its model load allocate and free gigabytes
//! of blocks under 32 MiB (dlmalloc's own threshold for a mapping of their own): Rust held 3 GiB
//! at its peak, 221 MiB a minute later, and the heap still held 3 GiB of direct memory that
//! nothing else could use (2026-12-13). Blocks of their own keep the large ones out of the heap.
//!
//! A binary takes it as its global allocator (`#[global_allocator]`); [`figures`] reports what
//! it holds.

use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{c_int, c_void};
use core::sync::atomic::{AtomicUsize, Ordering};
use std::alloc::System;
use std::collections::BTreeMap;
use std::sync::Mutex;

unsafe extern "C" {
    // libkernel's: 0, or an `SCE_KERNEL_ERROR_*`.
    fn sceKernelGetDirectMemorySize() -> i64;
    fn sceKernelMapDirectMemory(address: *mut *mut c_void, length: usize, protection: c_int, flags: c_int, physical: i64, alignment: usize) -> c_int;
    fn sceKernelMunmap(address: *mut c_void, length: usize) -> c_int;
    fn sceKernelReleaseDirectMemory(physical: i64, length: usize) -> c_int;
}

/// The smallest block given direct memory of its own: at most a quarter of its 64 KiB units is
/// past its end. At 1 MiB, Rust's blocks of their own peaked at 291 MiB of its 3 GiB: the rest was
/// smaller (2026-12-13).
pub const DIRECT_FROM: usize = 256 << 10;
/// Direct memory's unit, which a block's length and alignment are whole multiples of.
const UNIT: usize = 64 << 10;
/// Memory the CPU reads and writes (`ps5platform/kernel.h`'s `PS5_KERNEL_DIRECT_TYPE_CPU`, and its
/// CPU read and write bits).
const CPU: c_int = 12;
const READ_WRITE: c_int = 0x01 | 0x02;

/// The title's Rust allocator.
pub struct Allocator;

/// The bytes Rust holds now and at most, of the heap and of blocks of their own; how many blocks.
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static DIRECT: AtomicUsize = AtomicUsize::new(0);
static DIRECT_PEAK: AtomicUsize = AtomicUsize::new(0);

/// What the allocator holds: the bytes Rust holds now and at most, and the bytes of direct memory
/// its blocks of their own hold now and at most, and how many there are; and by the size of a
/// block (bucket `n` holds the blocks of 2^n bytes up to 2^(n+1)), the bytes they hold now and
/// the most each bucket has held.
pub struct Figures {
    pub live: usize,
    pub peak: usize,
    pub direct: usize,
    pub direct_peak: usize,
    pub blocks: usize,
    pub by_size: [(usize, usize); SIZES],
}

/// The buckets of [`Figures::by_size`]: blocks up to 2^SIZES bytes, the largest in the last.
pub const SIZES: usize = 40;
static BY_SIZE: [AtomicUsize; SIZES] = [const { AtomicUsize::new(0) }; SIZES];
static BY_SIZE_PEAK: [AtomicUsize; SIZES] = [const { AtomicUsize::new(0) }; SIZES];

fn bucket(size: usize) -> usize {
    (usize::BITS - 1 - size.max(1).leading_zeros()).min(SIZES as u32 - 1) as usize
}

/// `size` bytes more, or fewer, held in blocks of that size.
fn sized(size: usize, added: bool) {
    let bucket = bucket(size);
    match added {
        true => count(size, 0, &BY_SIZE[bucket], &BY_SIZE_PEAK[bucket]),
        false => count(0, size, &BY_SIZE[bucket], &BY_SIZE_PEAK[bucket]),
    }
}

/// What [`Allocator`] holds now.
pub fn figures() -> Figures {
    Figures {
        live: LIVE.load(Ordering::Relaxed),
        peak: PEAK.load(Ordering::Relaxed),
        direct: DIRECT.load(Ordering::Relaxed),
        direct_peak: DIRECT_PEAK.load(Ordering::Relaxed),
        blocks: blocks().len(),
        by_size: core::array::from_fn(|bucket| (BY_SIZE[bucket].load(Ordering::Relaxed), BY_SIZE_PEAK[bucket].load(Ordering::Relaxed))),
    }
}

/// Each block of its own by its address: its direct memory, its length and its call site (in
/// [`SITES`]). Its nodes come from the heap, as blocks under [`DIRECT_FROM`] do, so taking the lock
/// allocates nothing under it again.
fn blocks() -> std::sync::MutexGuard<'static, BTreeMap<usize, (i64, usize, u16)>> {
    static BLOCKS: Mutex<BTreeMap<usize, (i64, usize, u16)>> = Mutex::new(BTreeMap::new());
    BLOCKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// ------------------------------------------------------------------ call sites (diagnostics)

unsafe extern "C" {
    // libunwind's (the title's unwind tables, as a C++ exception's).
    fn _Unwind_Backtrace(step: extern "C" fn(*mut c_void, *mut c_void) -> c_int, argument: *mut c_void) -> c_int;
    fn _Unwind_GetIP(context: *mut c_void) -> usize;
}

/// The return addresses a call site keeps, the allocator's own frames among them.
const FRAMES: usize = 28;
/// The call sites recorded; a block from any further one is counted under none.
const SITES: usize = 4096;
pub(crate) const NO_SITE: u16 = u16::MAX;

/// A call stack that has allocated blocks of their own: the bytes they hold now and at most, how
/// many there are now and how many it has made.
#[derive(Clone, Copy)]
struct Site {
    hash: u64,
    frames: [usize; FRAMES],
    depth: usize,
    live: usize,
    peak: usize,
    blocks: usize,
    made: usize,
}

impl Site {
    const NONE: Site = Site { hash: 0, frames: [0; FRAMES], depth: 0, live: 0, peak: 0, blocks: 0, made: 0 };
}

struct Sites {
    used: usize,
    table: [Site; SITES],
}

fn sites() -> std::sync::MutexGuard<'static, Sites> {
    static TABLE: Mutex<Sites> = Mutex::new(Sites { used: 0, table: [Site::NONE; SITES] });
    TABLE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Trace {
    frames: [usize; FRAMES],
    depth: usize,
}

extern "C" fn step(context: *mut c_void, trace: *mut c_void) -> c_int {
    // SAFETY: the `Trace` `call_site` passes, for this walk only.
    let trace = unsafe { &mut *trace.cast::<Trace>() };
    if trace.depth == FRAMES {
        return 4; // _URC_NORMAL_STOP
    }
    // SAFETY: the context of the frame being walked.
    trace.frames[trace.depth] = unsafe { _Unwind_GetIP(context) };
    trace.depth += 1;
    0 // _URC_NO_REASON
}

/// The calling stack's site, `length` bytes more held there; [`NO_SITE`] where the table is full.
/// Neither the walk nor the table allocates.
pub(crate) fn call_site(length: usize) -> u16 {
    let mut trace = Trace { frames: [0; FRAMES], depth: 0 };
    // SAFETY: `step` writes only into `trace`, which outlives the walk.
    unsafe { _Unwind_Backtrace(step, (&raw mut trace).cast()) };
    let frames = &trace.frames[..trace.depth];
    let hash = frames.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &frame| (hash ^ frame as u64).wrapping_mul(0x100_0000_01b3));
    let mut guard = sites();
    let sites = &mut *guard;
    let index = match sites.table[..sites.used].iter().position(|site| site.hash == hash && &site.frames[..site.depth] == frames) {
        Some(index) => index,
        None if sites.used < SITES => {
            sites.table[sites.used] = Site { hash, frames: trace.frames, depth: trace.depth, ..Site::NONE };
            sites.used += 1;
            sites.used - 1
        }
        None => return NO_SITE,
    };
    let site = &mut sites.table[index];
    site.live += length;
    site.peak = site.peak.max(site.live);
    site.blocks += 1;
    site.made += 1;
    index as u16
}

pub(crate) fn site_freed(index: u16, length: usize) {
    if index != NO_SITE {
        let site = &mut sites().table[usize::from(index)];
        site.live -= length;
        site.blocks -= 1;
    }
}

/// The call sites whose blocks of their own have held the most at once, the most first (at most
/// 12): each its bytes at most and now, its blocks now and made, and its return addresses.
pub fn call_sites(top: usize) -> Vec<String> {
    call_sites_by(top, false)
}

/// The `top` call sites, ordered by the bytes they hold now where `live`, else by their peak.
pub fn call_sites_by(top: usize, live: bool) -> Vec<String> {
    const TOP: usize = 12;
    let mut chosen = [Site::NONE; TOP];
    let count;
    {
        let sites = sites();
        let mut order = [(0usize, 0u16); SITES];
        for (index, site) in sites.table[..sites.used].iter().enumerate() {
            order[index] = (if live { site.live } else { site.peak }, index as u16);
        }
        let order = &mut order[..sites.used];
        order.sort_unstable_by(|a, b| b.cmp(a));
        count = order.len().min(top).min(TOP);
        for (slot, &(_, index)) in order[..count].iter().enumerate() {
            chosen[slot] = sites.table[usize::from(index)];
        }
    }
    chosen[..count]
        .iter()
        .map(|site| {
            let frames = site.frames[..site.depth].iter().map(|frame| format!("{frame:x}")).collect::<Vec<_>>().join(" ");
            format!("{} MiB at most, {} MiB now in {} blocks ({} made): {frames}", site.peak >> 20, site.live >> 20, site.blocks, site.made)
        })
        .collect()
}

fn count(added: usize, removed: usize, live: &AtomicUsize, peak: &AtomicUsize) {
    if added >= removed {
        let now = live.fetch_add(added - removed, Ordering::Relaxed) + (added - removed);
        peak.fetch_max(now, Ordering::Relaxed);
    } else {
        live.fetch_sub(removed - added, Ordering::Relaxed);
    }
}

/// A block of direct memory of its own for `layout`; null where none is free.
fn direct(layout: Layout) -> *mut u8 {
    let Some(length) = layout.size().checked_next_multiple_of(UNIT) else {
        return core::ptr::null_mut();
    };
    let alignment = layout.align().max(UNIT);
    let mut physical = 0i64;
    // SAFETY: an output this frame owns; the pool's whole range, from the top (`direct`).
    if unsafe { crate::direct::ps5_title_direct_high(0, sceKernelGetDirectMemorySize(), length, alignment, CPU, &mut physical) } != 0 {
        return core::ptr::null_mut();
    }
    let mut address = core::ptr::null_mut();
    // SAFETY: the direct memory just allocated, mapped where the kernel places it.
    if unsafe { sceKernelMapDirectMemory(&mut address, length, READ_WRITE, 0, physical, alignment) } != 0 || address.is_null() {
        unsafe { sceKernelReleaseDirectMemory(physical, length) };
        return core::ptr::null_mut();
    }
    let site = call_site(length);
    blocks().insert(address as usize, (physical, length, site));
    count(length, 0, &DIRECT, &DIRECT_PEAK);
    address.cast()
}

/// The length of the block of its own at `block`, if it is one.
fn direct_length(block: *mut u8) -> Option<usize> {
    blocks().get(&(block as usize)).map(|&(_, length, _)| length)
}

/// Returns the block of its own at `block` to the system: false where it is none.
fn release(block: *mut u8) -> bool {
    let Some((physical, length, site)) = blocks().remove(&(block as usize)) else {
        return false;
    };
    site_freed(site, length);
    // SAFETY: a block of this allocator's, which its owner is done with.
    unsafe {
        sceKernelMunmap(block.cast(), length);
        sceKernelReleaseDirectMemory(physical, length);
    }
    count(0, length, &DIRECT, &DIRECT_PEAK);
    true
}

// SAFETY: blocks of the layouts asked for, from the system's allocator or direct memory, each
// freed by the one it came from (a block of [`DIRECT_FROM`] or more is looked up, and only such a
// block can be one of its own).
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let block = match layout.size() >= DIRECT_FROM {
            true => match direct(layout) {
                block if block.is_null() => unsafe { System.alloc(layout) },
                block => block,
            },
            false => unsafe { System.alloc(layout) },
        };
        if !block.is_null() {
            count(layout.size(), 0, &LIVE, &PEAK);
            sized(layout.size(), true);
        }
        block
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if layout.size() < DIRECT_FROM {
            let block = unsafe { System.alloc_zeroed(layout) };
            if !block.is_null() {
                count(layout.size(), 0, &LIVE, &PEAK);
                sized(layout.size(), true);
            }
            return block;
        }
        let block = unsafe { self.alloc(layout) };
        if !block.is_null() {
            // SAFETY: the `size` bytes just allocated (direct memory comes as it was last left).
            unsafe { core::ptr::write_bytes(block, 0, layout.size()) };
        }
        block
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if layout.size() < DIRECT_FROM || !release(block) {
            unsafe { System.dealloc(block, layout) };
        }
        count(0, layout.size(), &LIVE, &PEAK);
        sized(layout.size(), false);
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let own = match layout.size() >= DIRECT_FROM {
            true => direct_length(block),
            false => None,
        };
        // Within the heap: its own realloc.
        if own.is_none() && size < DIRECT_FROM {
            let moved = unsafe { System.realloc(block, layout, size) };
            if !moved.is_null() {
                count(size, layout.size(), &LIVE, &PEAK);
                sized(layout.size(), false);
                sized(size, true);
            }
            return moved;
        }
        // A block of its own that still holds `size`, of DIRECT_FROM or more: in place.
        if let Some(length) = own {
            if (DIRECT_FROM..=length).contains(&size) {
                count(size, layout.size(), &LIVE, &PEAK);
                sized(layout.size(), false);
                sized(size, true);
                return block;
            }
        }
        // Elsewhere: a new block, the bytes kept, the old block freed.
        // SAFETY: the caller's layout with the new size, valid as `realloc` promises.
        let new_layout = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        let moved = unsafe { self.alloc(new_layout) };
        if !moved.is_null() {
            // SAFETY: both blocks hold at least the bytes copied, and are distinct.
            unsafe {
                core::ptr::copy_nonoverlapping(block, moved, layout.size().min(size));
                self.dealloc(block, layout);
            }
        }
        moved
    }
}
