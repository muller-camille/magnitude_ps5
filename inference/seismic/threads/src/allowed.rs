//! The PS5: the CPUs the system gives this process (5 of a console's 16 to a
//! payload), the one reading of them. Std's `available_parallelism` misses
//! them: its mask is wider than the console's kernel takes, so it falls
//! back to the machine's `hw.ncpu`.

use std::collections::BTreeSet;

/// The CPUs this process may run on (`cpuset_getaffinity` of its own
/// process), read with the narrowest mask the kernel takes: a mask narrower
/// than its `cpuset_t` is `ERANGE`. None where the kernel refuses the read.
///
/// # Panics
/// Where it fails otherwise, or takes no mask up to 1024 CPUs.
pub fn allowed() -> Option<BTreeSet<usize>> {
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
            return Some((0..words * 64).filter(|&cpu| mask[cpu / 64] & (1u64 << (cpu % 64)) != 0).collect());
        }
        let error = std::io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::ERANGE) => {}
            Some(libc::EPERM | libc::ENOSYS) => return None,
            _ => panic!("invariant violated: cpuset_getaffinity: {error}"),
        }
    }
    panic!("invariant violated: cpuset_getaffinity takes no mask up to 1024 CPUs")
}
