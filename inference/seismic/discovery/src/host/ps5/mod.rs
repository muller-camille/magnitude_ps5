//! The PS5, as a payload on its FreeBSD 11 kernel sees it: the process's
//! flexible memory (the budget its anonymous mappings draw from), `sysctl`'s
//! CPU and system software release, the CPUs the system gives it, and
//! CPUID's caches, each read through [`Sys`].
//!
//! The sources are those a payload reads without kernel access, as
//! `inference/ps5/probe` found them on a console: it is refused every
//! machine-wide memory figure (`hw.physmem`, `hw.realmem`, `hw.usermem` by
//! name and number, and the `vm.stats.vm` page queues), so its flexible
//! memory is its RAM. A title allocates from direct memory instead
//! (PS5_Vulkan's platform layer serves its `malloc` from it, and its Vulkan
//! driver's device memory comes from the same pool), so that is a title's
//! RAM ([`ProcessMemory`]).
//!
//! The pure readings build on every Unix host too, so their tests run off
//! the console; only [`LiveSys`] is the console's own.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
// Off the console only the tests use this module.
#![cfg_attr(not(target_vendor = "sie"), allow(dead_code, unused_imports))]

use super::resolve;
use seismic_topology::{CacheSize, DrmMemory, PciLocation, Reported, ReportedBy};
use std::num::NonZeroUsize;

/// Every OS read discovery makes on the PS5, its one owner. A `sysctl` name
/// may be undefined or refused to a payload ([`super::read`]); the process's
/// memory, CPUID, the page size and the CPU quota answer on every console.
pub(crate) trait Sys {
    /// Every byte `sysctlbyname(name)` reports; none where the kernel
    /// defines no such name (`ENOENT`), defines it but reports no value
    /// (`EINVAL`), or refuses it to this process.
    fn sysctl(&self, name: &str) -> Option<Vec<u8>>;
    /// The memory this process allocates from ([`ProcessMemory`]).
    fn memory(&self) -> ProcessMemory;
    /// CPUID `leaf`, `subleaf`: `eax`, `ebx`, `ecx`, `edx`.
    fn cpuid(&self, leaf: u32, subleaf: u32) -> [u32; 4];
    /// The CPUs this process may run on (`cpuset_getaffinity` of its own
    /// process); none where the kernel refuses it.
    fn affinity(&self) -> Option<std::collections::BTreeSet<usize>>;
    /// The host page size, through [`seismic_memory::host_page`].
    fn page(&self) -> u64;
    /// The CPUs the process may keep busy at once
    /// (`seismic_threads::quota`, their one owner).
    fn parallelism(&self) -> NonZeroUsize;
}

/// The memory this process allocates from. A payload's is its flexible
/// memory, the budget the PS5's kernel draws every anonymous mapping
/// (`mmap(MAP_ANON)`, the allocator's heap) from. A title's is direct
/// memory, the physical pool its allocator and its Vulkan driver's device
/// memory share (`inference/ps5/README.md`, "M3, the server as a title").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProcessMemory {
    /// Which pool it is.
    pub(crate) pool: Pool,
    /// The pool, in bytes: `sceKernelConfiguredFlexibleMemorySize`, or
    /// `sceKernelGetDirectMemorySize`.
    pub(crate) configured: u64,
    /// What of it is free: `sceKernelAvailableFlexibleMemorySize`, what of
    /// the budget is not mapped; or `sceKernelAvailableDirectMemorySize`, the
    /// largest free run of direct memory, which is the most one allocation
    /// can take and no more than all that is free.
    pub(crate) available: u64,
}

/// The pool a PS5 process allocates from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(target_vendor = "sie", allow(dead_code, reason = "a payload reads only flexible memory, a title only direct memory"))]
pub(crate) enum Pool {
    /// A payload's flexible memory.
    Flexible,
    /// A title's direct memory.
    Direct,
}

#[cfg(target_vendor = "sie")]
mod live;
#[cfg(target_vendor = "sie")]
pub(crate) use live::LiveSys;

/// The count `sysctl` `name` reports (a `u_int` or a `u_long`); none where
/// it reports none.
///
/// # Panics
/// Where it reports another width.
pub(super) fn sysctl_count(sys: &impl Sys, name: &str) -> Option<u64> {
    let bytes = sys.sysctl(name)?;
    Some(match *bytes.as_slice() {
        [a, b, c, d] => u64::from(u32::from_ne_bytes([a, b, c, d])),
        [a, b, c, d, e, f, g, h] => u64::from_ne_bytes([a, b, c, d, e, f, g, h]),
        _ => panic!("invariant violated: sysctl {name} returned {} bytes", bytes.len()),
    })
}

/// A C-string `sysctl` value, trimmed of trailing NULs and whitespace; none
/// where unreported or empty.
pub(super) fn sysctl_string(sys: &impl Sys, name: &str) -> Option<String> {
    let bytes = sys.sysctl(name)?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// The flexible memory configured for this process: all the RAM it may
/// map, the one memory figure the console gives a payload.
///
/// # Panics
/// Where it is zero.
pub(super) fn capacity(sys: &impl Sys) -> Reported<u64> {
    let memory = sys.memory();
    match (memory.configured, memory.pool) {
        (0, pool) => panic!("invariant violated: the PS5 gives this process no {pool:?} memory"),
        (bytes, Pool::Flexible) => Reported::new(bytes, ReportedBy::Ps5FlexibleMemory),
        (bytes, Pool::Direct) => Reported::new(bytes, ReportedBy::Ps5DirectMemory),
    }
}

/// The CPU's brand string (CPUID leaves `0x8000_0002` to `0x8000_0004`),
/// else the kernel's `hw.model` (on a console, the board's part number:
/// `100-000000891`), falling back to `"CPU (<arch>)"`.
pub(super) fn cpu_model(sys: &impl Sys) -> String {
    resolve(
        &[((), &|| brand(sys)), ((), &|| sysctl_string(sys, "hw.model"))],
        (),
        || format!("CPU ({})", std::env::consts::ARCH),
    )
    .0
}

/// CPUID's brand string, trimmed; none where the CPU has no brand leaves or
/// they are blank.
fn brand(sys: &impl Sys) -> Option<String> {
    if sys.cpuid(0x8000_0000, 0)[0] < 0x8000_0004 {
        return None;
    }
    let bytes: Vec<u8> = (0x8000_0002..=0x8000_0004).flat_map(|leaf| sys.cpuid(leaf, 0)).flat_map(u32::to_le_bytes).collect();
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// CPUID's vendor, signature and brand leaves (leaf 1's executing APIC ID
/// cleared: it names a core, not the machine) and the kernel's CPU count.
pub(super) fn cpu_identity(sys: &impl Sys) -> String {
    let mut cpu: Vec<(u32, [u32; 4])> = Vec::new();
    let max = sys.cpuid(0, 0)[0];
    for leaf in [0, 1].into_iter().filter(|&leaf| leaf <= max) {
        let mut report = sys.cpuid(leaf, 0);
        if leaf == 1 {
            report[1] = 0;
        }
        cpu.push((leaf, report));
    }
    let extended = sys.cpuid(0x8000_0000, 0)[0];
    for leaf in (0x8000_0002..=0x8000_0004).filter(|&leaf| leaf <= extended) {
        cpu.push((leaf, sys.cpuid(leaf, 0)));
    }
    serde_json::to_string(&(std::env::consts::ARCH, sysctl_count(sys, "hw.ncpu"), cpu))
        .unwrap_or_else(|error| panic!("invariant violated: integers serialize: {error}"))
}

/// The firmware release: `kern.sdk_version`'s major and minor (binary-coded
/// decimal in its top two bytes: `0x04030000` is 4.03), else the kernel's
/// own release (`kern.osrelease`), else `"PS5"`.
pub(super) fn os_build(sys: &impl Sys) -> String {
    resolve(
        &[
            ((), &|| {
                let version = u32::try_from(sysctl_count(sys, "kern.sdk_version")?).ok()?;
                let [major, minor, ..] = version.to_be_bytes();
                (version != 0).then(|| format!("PS5 {major:x}.{minor:02x}"))
            }),
            ((), &|| sysctl_string(sys, "kern.osrelease").map(|release| format!("PS5 (FreeBSD {release})"))),
        ],
        (),
        || "PS5".into(),
    )
    .0
}

/// The highest-level data or unified cache AMD's cache topology leaf
/// (CPUID `0x8000_001D`) describes, one instance per the logical CPUs that
/// share it of the kernel's (`hw.ncpu`, else the quota's), summed: on the
/// PS5's Zen 2, the L3 of each core complex, the last level before RAM.
/// [`CacheSize::UNREPORTED`] where the CPU has no such leaf
/// (`TopologyExtensions`, leaf `0x8000_0001` `ecx` bit 22) or it describes
/// no cache.
pub(super) fn last_level_cache(sys: &impl Sys) -> CacheSize {
    const TOPOLOGY_EXTENSIONS: u32 = 1 << 22;
    let extended = sys.cpuid(0x8000_0000, 0)[0];
    if extended < 0x8000_001D || sys.cpuid(0x8000_0001, 0)[2] & TOPOLOGY_EXTENSIONS == 0 {
        return CacheSize::UNREPORTED;
    }
    // Each subleaf one cache, until the null type (a CPU has a handful of
    // caches; the walk is bounded all the same); the highest level seen,
    // with its bytes and the logical CPUs sharing one instance.
    let mut highest: Option<(u32, u64, u64)> = None;
    for subleaf in 0..32 {
        let [eax, ebx, ecx, _] = sys.cpuid(0x8000_001D, subleaf);
        let (kind, level) = (eax & 0x1F, (eax >> 5) & 0x7);
        match kind {
            0 => break,
            // Data or unified: an instruction cache holds no operand.
            1 | 3 if highest.is_none_or(|(seen, ..)| level > seen) => {
                let field = |value: u32, shift: u32, bits: u32| u64::from((value >> shift) & ((1 << bits) - 1)) + 1;
                let bytes = field(ebx, 22, 10) * field(ebx, 12, 10) * field(ebx, 0, 12) * (u64::from(ecx) + 1);
                highest = Some((level, bytes, field(eax, 14, 12)));
            }
            _ => {}
        }
    }
    let Some((_, bytes, sharing)) = highest else {
        return CacheSize::UNREPORTED;
    };
    let logical = sysctl_count(sys, "hw.ncpu").filter(|&count| count > 0).unwrap_or(sys.parallelism().get() as u64);
    CacheSize {
        bytes: bytes * logical.div_ceil(sharing),
        is_last_level: true,
    }
}

/// The PS5 reports no condition of the host for the hardware report.
pub(super) fn diagnostics(_sys: &impl Sys) -> Vec<seismic_topology::Diagnostic> {
    Vec::new()
}

/// No cross-sample history is latched on the PS5.
pub(crate) fn reset_sample_history() {}

/// The console has no Linux DRM sysfs interface.
pub(crate) fn device_drm_memory(_sys: &impl Sys, _location: PciLocation) -> Option<DrmMemory> {
    None
}

/// The console's GPU allocations charge no host virtual commit (a Windows WDDM figure).
pub(crate) fn commit_headroom(_sys: &impl Sys) -> Option<u64> {
    None
}

mod memory;
mod topology;
#[cfg(test)]
mod tests;

pub(crate) use memory::{sample, sample_with_limits};
pub(crate) use topology::{device_node, firmware, pin, place_process, processors};
