//! `getentropy(3)`, which appeared in FreeBSD 12: the console's libc, FreeBSD 11's, has none.
//! aws-lc (rustls's crypto, through reqwest) seeds its generator from it; `build.sh` gives aws-lc
//! the declaration (`include/getentropy.h`), and this is the definition it links against.

use std::ffi::{c_int, c_void};

/// The most one call may fill, as POSIX sets it (`GETENTROPY_MAX`).
const MAX: usize = 256;

/// Fills `length` bytes at `buffer` from `arc4random_buf`, the console's own generator, which
/// std and `ps5-std-rt`'s `getrandom` already draw from. More than [`MAX`] bytes fail with `EIO`,
/// as `getentropy` does.
///
/// # Safety
/// `buffer` is valid for `length` bytes of writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getentropy(buffer: *mut c_void, length: usize) -> c_int {
    if length > MAX {
        // SAFETY: `__error` is this thread's `errno`.
        unsafe { *libc::__error() = libc::EIO };
        return -1;
    }
    // SAFETY: the caller's buffer is valid for `length` bytes.
    unsafe { libc::arc4random_buf(buffer, length) };
    0
}
