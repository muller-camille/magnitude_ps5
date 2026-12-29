//! The sources `seismic-discovery` reads on the PS5
//! (`seismic/discovery/src/host/ps5`), each as this console answers it: a
//! source a payload is refused is one the host module goes past.

use super::{report, sysctl_u64};
use std::ffi::CString;

unsafe extern "C" {
    fn sceKernelConfiguredFlexibleMemorySize(size: *mut usize) -> i32;
    fn sceKernelAvailableFlexibleMemorySize(size: *mut usize) -> i32;
    fn sceKernelGetDirectMemorySize() -> usize;
}

/// `CTL_HW` and its memory OIDs, read by number: a kernel may answer an OID
/// whose name it does not resolve.
const MEMORY_OIDS: [(&str, [libc::c_int; 2]); 3] =
    [("hw.physmem", [6, 5]), ("hw.usermem", [6, 6]), ("hw.realmem", [6, 12])];

pub(crate) fn report_all() {
    for name in [
        "hw.physmem",
        "hw.ncpu",
        "hw.pagesize",
        "kern.sdk_version",
        "vm.stats.vm.v_page_size",
        "vm.stats.vm.v_free_count",
        "vm.stats.vm.v_free_target",
        "vm.stats.vm.v_cache_count",
        "vm.stats.vm.v_inactive_count",
    ] {
        report(&format!("sysctl {name}"), sysctl_u64(name).map(|value| format!("{value} ({value:#x})")));
    }
    for name in ["hw.model", "kern.osrelease"] {
        report(&format!("sysctl {name}"), sysctl_string(name));
    }
    for name in ["hw.usermem", "hw.realmem", "vm.kmem_size", "vm.stats.vm.v_page_count"] {
        report(&format!("sysctl {name}"), sysctl_u64(name).map(|value| format!("{value} ({value:#x})")));
    }
    for (name, oid) in MEMORY_OIDS {
        report(&format!("sysctl {name} by OID {oid:?}"), sysctl_oid(oid).map(|value| format!("{value} ({})", super::gib(value))));
    }
    // SAFETY: takes nothing, returns a size.
    let direct = unsafe { sceKernelGetDirectMemorySize() } as u64;
    report("direct_memory", Ok::<_, String>(format!("{direct} ({})", super::gib(direct))));
    report("flexible_memory", flexible_memory());
    report("affinity", affinity());
    report("cache_leaves", cache_leaves());
}

fn sysctl_oid(oid: [libc::c_int; 2]) -> Result<u64, String> {
    let mut value = [0u8; 8];
    let mut length = value.len();
    // SAFETY: `value` holds `length` writable bytes; the OID is two levels.
    let status =
        unsafe { libc::sysctl(oid.as_ptr(), 2, value.as_mut_ptr().cast(), &mut length, std::ptr::null(), 0) };
    if status != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    match length {
        4 => Ok(u64::from(u32::from_ne_bytes([value[0], value[1], value[2], value[3]]))),
        8 => Ok(u64::from_ne_bytes(value)),
        other => Err(format!("{other} bytes")),
    }
}

fn sysctl_string(name: &str) -> Result<String, String> {
    let key = CString::new(name).map_err(|error| error.to_string())?;
    let mut value = [0u8; 256];
    let mut length = value.len();
    // SAFETY: `value` holds `length` writable bytes; the name is NUL-terminated.
    let status =
        unsafe { libc::sysctlbyname(key.as_ptr(), value.as_mut_ptr().cast(), &mut length, std::ptr::null(), 0) };
    if status != 0 {
        return Err(format!("sysctl {name}: {}", std::io::Error::last_os_error()));
    }
    let text = &value[..length];
    let end = text.iter().position(|&byte| byte == 0).unwrap_or(text.len());
    Ok(format!("{:?}", String::from_utf8_lossy(&text[..end])))
}

fn flexible_memory() -> Result<String, String> {
    let size = |name: &str, call: unsafe extern "C" fn(*mut usize) -> i32| {
        let mut size = 0usize;
        // SAFETY: the call writes one `size_t`.
        match unsafe { call(&mut size) } {
            0 => Ok(size as u64),
            status => Err(format!("{name}: {:#x}", status as u32)),
        }
    };
    let configured = size("sceKernelConfiguredFlexibleMemorySize", sceKernelConfiguredFlexibleMemorySize)?;
    let available = size("sceKernelAvailableFlexibleMemorySize", sceKernelAvailableFlexibleMemorySize)?;
    Ok(format!("{} available of {} configured", super::gib(available), super::gib(configured)))
}

fn affinity() -> Result<String, String> {
    let mut mask = [0u64; 16];
    for words in [1, 2, 4, 8, 16] {
        // SAFETY: `mask` holds `words` writable words.
        let status = unsafe {
            libc::cpuset_getaffinity(
                libc::CPU_LEVEL_WHICH,
                libc::CPU_WHICH_PID,
                -1,
                words * std::mem::size_of::<u64>(),
                mask.as_mut_ptr().cast(),
            )
        };
        if status == 0 {
            let cpus: Vec<usize> = (0..words * 64).filter(|&cpu| mask[cpu / 64] & (1u64 << (cpu % 64)) != 0).collect();
            return Ok(format!("CPUs {cpus:?} in a mask of {} bytes", words * 8));
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ERANGE) {
            return Err(format!("cpuset_getaffinity: {error}"));
        }
    }
    Err("cpuset_getaffinity: ERANGE up to 128 bytes".into())
}

/// AMD's cache topology leaf (CPUID `0x8000_001D`), each subleaf raw.
fn cache_leaves() -> Result<String, String> {
    use std::arch::x86_64::__cpuid_count;
    // SAFETY: CPUID is present on every x86_64 CPU.
    let extended = unsafe { __cpuid_count(0x8000_0000, 0) }.eax;
    // SAFETY: as above.
    let features = unsafe { __cpuid_count(0x8000_0001, 0) }.ecx;
    if extended < 0x8000_001D || features & (1 << 22) == 0 {
        return Err(format!("no cache topology leaf (max {extended:#x}, ecx {features:#x})"));
    }
    let leaves: Vec<String> = (0..8)
        .map(|subleaf| {
            // SAFETY: as above.
            let leaf = unsafe { __cpuid_count(0x8000_001D, subleaf) };
            format!("[{:#x} {:#x} {:#x}]", leaf.eax, leaf.ebx, leaf.ecx)
        })
        .collect();
    Ok(leaves.join(" "))
}
