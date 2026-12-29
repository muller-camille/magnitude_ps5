//! Direct memory for the CPU from the top of the pool down.
//!
//! RADV's winsys takes the GPU's direct memory first fit over the whole pool, from the bottom.
//! CPU memory taken the same way lands among the GPU's, and what is freed leaves holes that split
//! the pool: after a model's assessment, 10.6 GiB of direct memory was free in 48 runs, the largest
//! 8.9 GiB (2026-12-13). RADV's heap budget, which the engine plans a load against, is the largest
//! run, and a Vulkan allocation needs one run of its own. So the CPU's direct memory comes from the
//! top: the title heap's segments (`heap`), Rust's blocks of their own (`allocator`) and seismic's
//! host maps. The GPU's free memory then
//! stays one run, between the two.

use core::ffi::c_int;

unsafe extern "C" {
    // libkernel's: 0, or an `SCE_KERNEL_ERROR_*`.
    fn sceKernelAllocateDirectMemory(start: i64, end: i64, length: usize, alignment: usize, kind: c_int, physical: *mut i64) -> c_int;
    fn sceKernelAvailableDirectMemorySize(start: i64, end: i64, alignment: usize, physical: *mut i64, available: *mut usize) -> c_int;
}

/// Direct memory's unit, which a search's bounds are whole multiples of.
const UNIT: i64 = 64 << 10;
/// Searches made again when another thread took the room found first.
const TRIES: usize = 4;

/// `sceKernelAllocateDirectMemory`'s call, placing the `length` bytes as high in `start..end` as
/// there is room: the search starts at the highest multiple of the unit with room for them above
/// it (a binary search, each step asking the kernel for the largest free run above), and the
/// kernel's first fit from there is the highest run that holds them. A first fit over growing
/// windows from the top left a hole below what was placed each time a window grew: 1 GiB of the
/// pool, free but apart from the GPU's run (2026-12-13).
///
/// # Safety
///
/// As `sceKernelAllocateDirectMemory`: `physical` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_title_direct_high(start: i64, end: i64, length: usize, alignment: usize, kind: c_int, physical: *mut i64) -> c_int {
    let unit = i64::try_from(alignment).unwrap_or(i64::MAX).max(UNIT);
    let bytes = i64::try_from(length).unwrap_or(i64::MAX);
    // Whether a run of `length` bytes at `alignment` is free in `low..end`.
    let room = |low: i64| {
        let (mut at, mut size) = (0i64, 0usize);
        // SAFETY: outputs this frame owns.
        unsafe { sceKernelAvailableDirectMemorySize(low, end, alignment, &mut at, &mut size) == 0 && size >= length }
    };
    for _ in 0..TRIES {
        let top = start.max((end.saturating_sub(bytes) / unit) * unit);
        if !room(start) {
            break;
        }
        // `fits` has room above it and `over` none (or is the top, which is tried first).
        let (mut fits, mut over) = (start, top);
        if room(top) {
            fits = top;
        }
        while over - fits > unit {
            let middle = fits + ((over - fits) / 2 / unit).max(1) * unit;
            match room(middle) {
                true => fits = middle,
                false => over = middle,
            }
        }
        // SAFETY: the caller's request, in the top part of its range with room.
        if unsafe { sceKernelAllocateDirectMemory(fits, end, length, alignment, kind, physical) } == 0 {
            return 0;
        }
    }
    // SAFETY: the caller's request as it made it: its first fit, or its error.
    unsafe { sceKernelAllocateDirectMemory(start, end, length, alignment, kind, physical) }
}
