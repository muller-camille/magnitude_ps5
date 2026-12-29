//! FreeBSD's libkvm and libprocstat, which sysinfo lists processes and swap through (hf-hub,
//! hf-xet and xet-runtime's process monitor and log cleanup): the console ships neither.
//!
//! `kvm_openfiles` fails, as it does where `/dev/mem` is closed to a process, and sysinfo then
//! reports no processes and no swap. Every other call takes the handle it never returns; each
//! fails as its manual page says it fails, should one be reached all the same.

use std::ffi::{c_char, c_int, c_void};

/// Why every `kvm_openfiles` fails, as libkvm writes it into the caller's buffer.
const UNAVAILABLE: &[u8] = b"libkvm: not available to a PS5 payload\0";

/// `kvm_openfiles(3)`: none, with [`UNAVAILABLE`] in `errbuf` (`_POSIX2_LINE_MAX` bytes).
///
/// # Safety
/// `errbuf` is null, or valid for `_POSIX2_LINE_MAX` bytes of writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kvm_openfiles(
    _execfile: *const c_char,
    _corefile: *const c_char,
    _swapfile: *const c_char,
    _flags: c_int,
    errbuf: *mut c_char,
) -> *mut c_void {
    if !errbuf.is_null() {
        // SAFETY: the caller's buffer holds `_POSIX2_LINE_MAX` (2048) bytes, more than these.
        unsafe { std::ptr::copy_nonoverlapping(UNAVAILABLE.as_ptr().cast(), errbuf, UNAVAILABLE.len()) };
    }
    std::ptr::null_mut()
}

/// `kvm_getprocs(3)`: no processes.
///
/// # Safety
/// `count` is null or valid for a write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kvm_getprocs(_kd: *mut c_void, _op: c_int, _arg: c_int, count: *mut c_int) -> *mut c_void {
    if !count.is_null() {
        // SAFETY: the caller's count is valid for a write.
        unsafe { *count = 0 };
    }
    std::ptr::null_mut()
}

/// `kvm_getargv(3)`: none.
#[unsafe(no_mangle)]
pub extern "C" fn kvm_getargv(_kd: *mut c_void, _process: *const c_void, _limit: c_int) -> *mut *mut c_char {
    std::ptr::null_mut()
}

/// `kvm_getenvv(3)`: none.
#[unsafe(no_mangle)]
pub extern "C" fn kvm_getenvv(_kd: *mut c_void, _process: *const c_void, _limit: c_int) -> *mut *mut c_char {
    std::ptr::null_mut()
}

/// `kvm_getswapinfo(3)`: fails.
#[unsafe(no_mangle)]
pub extern "C" fn kvm_getswapinfo(_kd: *mut c_void, _swap: *mut c_void, _limit: c_int, _flags: c_int) -> c_int {
    -1
}

/// `kvm_close(3)`: there is nothing to close.
#[unsafe(no_mangle)]
pub extern "C" fn kvm_close(_kd: *mut c_void) -> c_int {
    0
}

/// `procstat_open_sysctl(3)`: none.
#[unsafe(no_mangle)]
pub extern "C" fn procstat_open_sysctl() -> *mut c_void {
    std::ptr::null_mut()
}

/// `procstat_getfiles(3)`: none.
#[unsafe(no_mangle)]
pub extern "C" fn procstat_getfiles(_procstat: *mut c_void, _process: *mut c_void, _mapped: c_int) -> *mut c_void {
    std::ptr::null_mut()
}

/// `procstat_freefiles(3)`: there is nothing to free.
#[unsafe(no_mangle)]
pub extern "C" fn procstat_freefiles(_procstat: *mut c_void, _files: *mut c_void) {}

/// `procstat_close(3)`: there is nothing to close.
#[unsafe(no_mangle)]
pub extern "C" fn procstat_close(_procstat: *mut c_void) {}
