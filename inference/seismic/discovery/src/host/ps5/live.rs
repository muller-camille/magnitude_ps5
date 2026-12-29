//! The console's own readings: `sysctlbyname`, `libkernel`'s flexible or
//! direct memory calls and CPUID; the CPUs the system gives the process through
//! their one owner, `seismic_threads::allowed`.

use super::super::read;
use super::{Pool, ProcessMemory, Sys};
use std::collections::BTreeSet;
use std::num::NonZeroUsize;

/// The running console's readings.
pub(crate) struct LiveSys;

#[cfg(not(ps5_title))]
unsafe extern "C" {
    // `libkernel_web`, which every payload links (`inference/ps5`'s target):
    // 0, or an `SCE_KERNEL_ERROR_*` ([`sce`]).
    fn sceKernelConfiguredFlexibleMemorySize(size: *mut usize) -> i32;
    fn sceKernelAvailableFlexibleMemorySize(size: *mut usize) -> i32;
}

#[cfg(ps5_title)]
unsafe extern "C" {
    // libkernel's, as a title has them: the pool's size in bytes; and
    // the largest free run in [start, end) at `alignment` (0, or an
    // `SCE_KERNEL_ERROR_*`, `ENOMEM` where none is free).
    fn sceKernelGetDirectMemorySize() -> i64;
    fn sceKernelAvailableDirectMemorySize(start: i64, end: i64, alignment: usize, physical: *mut i64, available: *mut usize) -> i32;
}

/// Direct memory's allocation unit, which a free run is counted in.
#[cfg(ps5_title)]
const DIRECT_UNIT: usize = 64 << 10;

/// The most free runs [`free_direct`] counts: past them, the rest of the pool
/// counts as taken.
#[cfg(ps5_title)]
const FREE_RUNS: usize = 1024;

/// Direct memory free in `[0, end)`: every free run of at least
/// [`DIRECT_UNIT`], each found as the largest in a part of the range not yet
/// searched, up to [`FREE_RUNS`] runs. libkernel reports only the largest
/// run in a range; once the title has allocated and freed, the free memory
/// lies in several runs, and an allocation of the title (the heap's
/// segments, the Vulkan driver's device memory) takes one run, not the pool.
#[cfg(ps5_title)]
fn free_direct(end: i64) -> u64 {
    let mut free = 0u64;
    let mut unsearched = vec![(0i64, end)];
    let mut runs = 0;
    while let Some((start, end)) = unsearched.pop() {
        if start >= end || runs == FREE_RUNS {
            continue;
        }
        let (mut physical, mut size) = (0i64, 0usize);
        // SAFETY: two outputs this frame owns.
        let status = unsafe { sceKernelAvailableDirectMemorySize(start, end, DIRECT_UNIT, &mut physical, &mut size) };
        match sce("sceKernelAvailableDirectMemorySize", status) {
            Ok(()) if size > 0 => {
                runs += 1;
                free += size as u64;
                unsearched.push((start, physical));
                unsearched.push((physical.saturating_add(size as i64), end));
            }
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(libc::ENOMEM) => {}
            Err(error) => panic!("invariant violated: sceKernelAvailableDirectMemorySize: {error}"),
        }
    }
    free
}

/// A `libkernel` call's status: `SCE_KERNEL_ERROR_*` is `0x8002_0000 |
/// errno`.
///
/// # Panics
/// Where it is no such error.
fn sce(what: &str, status: i32) -> std::io::Result<()> {
    match status as u32 {
        0 => Ok(()),
        code if code & 0xFFFF_0000 == 0x8002_0000 => Err(std::io::Error::from_raw_os_error((code & 0xFFFF) as i32)),
        code => panic!("invariant violated: {what} returned {code:#x}"),
    }
}

/// `sysctlbyname(name)` into `buffer`, or its length alone without one: the
/// bytes the kernel wrote, or would write.
fn sysctl_into(name: &std::ffi::CStr, buffer: Option<&mut [u8]>) -> std::io::Result<usize> {
    let (pointer, mut length): (*mut libc::c_void, usize) = match buffer {
        Some(buffer) => (buffer.as_mut_ptr().cast(), buffer.len()),
        None => (std::ptr::null_mut(), 0),
    };
    match unsafe { libc::sysctlbyname(name.as_ptr(), pointer, &mut length, std::ptr::null(), 0) } {
        0 => Ok(length),
        _ => Err(std::io::Error::last_os_error()),
    }
}

impl Sys for LiveSys {
    fn sysctl(&self, name: &str) -> Option<Vec<u8>> {
        let text = std::ffi::CString::new(name)
            .unwrap_or_else(|_| panic!("invariant violated: sysctl name {name:?} holds a NUL"));
        // `EINVAL`: a name the kernel defines and reports no value of here.
        let answered = |result: std::io::Result<usize>| match result {
            Err(error) if error.raw_os_error() == Some(libc::EINVAL) => None,
            result => read(format_args!("sysctl {name}"), result),
        };
        let mut bytes = vec![0u8; answered(sysctl_into(&text, None))?];
        let length = answered(sysctl_into(&text, Some(&mut bytes)))?;
        bytes.truncate(length);
        Some(bytes)
    }

    #[cfg(not(ps5_title))]
    fn memory(&self) -> ProcessMemory {
        let size = |what: &str, call: unsafe extern "C" fn(*mut usize) -> i32| {
            let mut size = 0usize;
            match sce(what, unsafe { call(&mut size) }) {
                Ok(()) => size as u64,
                Err(error) => panic!("invariant violated: {what}: {error}"),
            }
        };
        ProcessMemory {
            pool: Pool::Flexible,
            configured: size("sceKernelConfiguredFlexibleMemorySize", sceKernelConfiguredFlexibleMemorySize),
            available: size("sceKernelAvailableFlexibleMemorySize", sceKernelAvailableFlexibleMemorySize),
        }
    }

    #[cfg(ps5_title)]
    fn memory(&self) -> ProcessMemory {
        // SAFETY: no arguments.
        let configured = unsafe { sceKernelGetDirectMemorySize() };
        ProcessMemory { pool: Pool::Direct, configured: configured.max(0) as u64, available: free_direct(configured) }
    }

    fn cpuid(&self, leaf: u32, subleaf: u32) -> [u32; 4] {
        // SAFETY: CPUID is present on every x86_64 CPU.
        let report = unsafe { std::arch::x86_64::__cpuid_count(leaf, subleaf) };
        [report.eax, report.ebx, report.ecx, report.edx]
    }

    fn affinity(&self) -> Option<BTreeSet<usize>> {
        seismic_threads::allowed::allowed()
    }

    fn page(&self) -> u64 {
        static PAGE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        *PAGE.get_or_init(|| {
            seismic_memory::host_page().unwrap_or_else(|error| panic!("invariant violated: the host page: {error}"))
        })
    }

    fn parallelism(&self) -> NonZeroUsize {
        seismic_threads::quota()
    }
}
