//! The title's calls into the console's modules (see the crate's docs).

#![allow(clippy::missing_safety_doc)]

use crate::path::absolute;
use core::ffi::{c_char, c_int, c_void, CStr};
use core::ptr;

extern "C" {
    fn __error() -> *mut c_int;
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn dup(fd: c_int) -> c_int;
    fn dup2(fd: c_int, target: c_int) -> c_int;
    fn getpid() -> libc::pid_t;
    fn ioctl(fd: c_int, request: libc::c_ulong, ...) -> c_int;
    fn accept(fd: c_int, address: *mut libc::sockaddr, length: *mut libc::socklen_t) -> c_int;
    fn pipe(fds: *mut c_int) -> c_int;
    // libkernel's, in FreeBSD 11's layouts as libc's are here (no versions: see the forwarders).
    fn stat(path: *const c_char, buffer: *mut libc::stat) -> c_int;
    fn fstat(fd: c_int, buffer: *mut libc::stat) -> c_int;
    fn kevent(queue: c_int, changes: *const libc::kevent, change_count: c_int, events: *mut libc::kevent, event_count: c_int, timeout: *const libc::timespec) -> c_int;
    fn sysctl(name: *const c_int, length: u32, old: *mut c_void, old_length: *mut usize, new: *const c_void, new_length: usize) -> c_int;
    fn pthread_set_name_np(thread: libc::pthread_t, name: *const c_char);
    // libkernel's kernel-log writer, and its sleep.
    fn sceKernelDebugOutText(channel: c_int, text: *const c_char) -> c_int;
    fn sceKernelUsleep(microseconds: u32) -> c_int;
    // The platform layer's (the RADV recipe binds `mkstemps` to it).
    fn mkstemps(template: *mut c_char, suffix: c_int) -> c_int;
    // The platform layer's: `access` (the RADV recipe binds it to `ps5_access`, as libkernel's
    // refuses a title), and the path an `*at` call names, from the directories `openat` opened.
    fn access(path: *const c_char, mode: c_int) -> c_int;
    fn ps5p_resolve_at(directory: c_int, name: *const c_char, out: *mut c_char, size: usize) -> c_int;
    // The platform layer's (title/link.sh binds `readdir` to it, on its own `opendir`).
    fn readdir(directory: *mut c_void) -> *mut libc::dirent;
    // libkernel's own, behind `--wrap` (title/link.sh).
    fn __real_fcntl(fd: c_int, command: c_int, argument: usize) -> c_int;
    fn __real_socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn __real_close(fd: c_int) -> c_int;
    fn __real_open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn __real_write(fd: c_int, buffer: *const c_void, length: usize) -> isize;
    fn utimes(path: *const c_char, times: *const libc::timeval) -> c_int;
    // libSceNet: the console's name resolver.
    fn sceNetInit() -> c_int;
    fn sceNetPoolCreate(name: *const c_char, size: c_int, flags: c_int) -> c_int;
    fn sceNetResolverCreate(name: *const c_char, pool: c_int, flags: c_int) -> c_int;
    fn sceNetResolverStartNtoa(resolver: c_int, name: *const c_char, address: *mut u32, timeout: c_int, retries: c_int, flags: c_int) -> c_int;
    fn sceNetResolverDestroy(resolver: c_int) -> c_int;
}

/// The calling thread's `errno` set to `error`, and -1.
unsafe fn fail(error: c_int) -> c_int {
    unsafe { *__error() = error };
    -1
}

// -------------------------------------------------------------------------------------------
// FreeBSD 11's versions. libc in those layouts calls these by their old versions' names
// (`stat@FBSD_1.0`), which no stub has versions to match: title/link.sh binds each name to its
// forwarder here, which calls libkernel's own, in the same layout.

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_title_stat(path: *const c_char, buffer: *mut libc::stat) -> c_int {
    unsafe { stat(path, buffer) }
}

/// `lstat`, as `stat`: a title may not call libkernel's `lstat` (EPERM), and `/data` holds no
/// symbolic links for the two to differ on. title/link.sh binds the plain name here too, for the
/// platform's `fstatat` (AT_SYMLINK_NOFOLLOW) and RADV's C.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_title_lstat(path: *const c_char, buffer: *mut libc::stat) -> c_int {
    unsafe { stat(path, buffer) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_title_fstat(fd: c_int, buffer: *mut libc::stat) -> c_int {
    unsafe { fstat(fd, buffer) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_title_kevent(
    queue: c_int,
    changes: *const libc::kevent,
    change_count: c_int,
    events: *mut libc::kevent,
    event_count: c_int,
    timeout: *const libc::timespec,
) -> c_int {
    unsafe { kevent(queue, changes, change_count, events, event_count, timeout) }
}

// -------------------------------------------------------------------------------------------
// Directories. The platform layer's `opendir` and `readdir` serve the title (C and Rust alike,
// in FreeBSD 11's layout); std reads with `readdir_r`, which it lacks.

/// `readdir_r(3)` on the platform layer's `readdir`: 0 with the entry or a null `*result` at the
/// end, an error's number otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn readdir_r(directory: *mut c_void, entry: *mut libc::dirent, result: *mut *mut libc::dirent) -> c_int {
    unsafe { *__error() = 0 };
    let next = unsafe { readdir(directory) };
    if next.is_null() {
        unsafe { *result = ptr::null_mut() };
        return unsafe { *__error() };
    }
    unsafe {
        ptr::copy_nonoverlapping(next, entry, 1);
        // The platform's readdir sets an entry's type and name alone; std reads the name by its
        // length (d_namlen), and the record's own length is the entry's.
        (*entry).d_namlen = CStr::from_ptr((*entry).d_name.as_ptr()).to_bytes().len() as u8;
        (*entry).d_reclen = core::mem::size_of::<libc::dirent>() as u16;
        *result = entry;
    }
    0
}

// -------------------------------------------------------------------------------------------
// Descriptor paths. A title may not set a file's times through its descriptor (`futimes`:
// ENOSYS), which the platform's `futimens` does, and std's `File::set_modified` calls: the
// wrapped `open` remembers each descriptor's path, and `futimens` sets the times by it.

/// Each open descriptor's absolute path, as `open` was given it.
fn paths() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<c_int, Vec<u8>>> {
    static PATHS: std::sync::Mutex<std::collections::BTreeMap<c_int, Vec<u8>>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
    PATHS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The title's open descriptors on one line: how many there are of each kind and how many the
/// system allows, then the paths `open` gave the files, folders and devices among them, the most
/// held first, each with how many descriptors hold it. What a descriptor leak holds shows here.
pub fn descriptor_census() -> String {
    // SAFETY: no arguments.
    let limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) }.clamp(0, 1 << 16) as c_int;
    let known = paths().clone();
    let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
    let mut held = std::collections::BTreeMap::<&[u8], usize>::new();
    for fd in 0..limit {
        // SAFETY: an all-zero stat is a valid one, which fstat fills.
        let mut status: libc::stat = unsafe { core::mem::zeroed() };
        // SAFETY: an output this frame owns.
        if unsafe { libc::fstat(fd, &mut status) } != 0 {
            continue;
        }
        let kind = match status.st_mode & libc::S_IFMT {
            libc::S_IFREG => "files",
            libc::S_IFDIR => "folders",
            libc::S_IFCHR => "devices",
            libc::S_IFSOCK => "sockets",
            libc::S_IFIFO => "pipes or kqueues",
            _ => "others",
        };
        *kinds.entry(kind).or_default() += 1;
        if matches!(kind, "files" | "folders" | "devices") {
            let path = known.get(&fd).map_or(&b"(opened elsewhere)"[..], Vec::as_slice);
            *held.entry(path).or_default() += 1;
        }
    }
    let total: usize = kinds.values().sum();
    let kinds = kinds.iter().map(|(kind, count)| format!("{count} {kind}")).collect::<Vec<_>>().join(", ");
    let mut held = held.into_iter().collect::<Vec<_>>();
    held.sort_by(|a, b| b.1.cmp(&a.1));
    let held = held
        .iter()
        .take(12)
        .map(|(path, count)| format!("{count}x {}", String::from_utf8_lossy(path)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{total} of {limit} open ({kinds}); {held}")
}

/// `open(2)`, which remembers the descriptor's path. Every caller's `open` comes here (title/link.sh
/// wraps it), the platform's `openat` among them, with the path it resolved.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_open(path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    let fd = unsafe { __real_open(path, flags, mode) };
    if fd >= 0 && !path.is_null() {
        // SAFETY: the caller's NUL-terminated path.
        let full = absolute(None, unsafe { CStr::from_ptr(path) }.to_bytes());
        paths().insert(fd, full);
    }
    fd
}

/// FreeBSD's `UTIME_NOW` and `UTIME_OMIT`, in a timespec's nanoseconds.
const UTIME_NOW: libc::c_long = -1;
const UTIME_OMIT: libc::c_long = -2;

/// `futimens(2)` by the descriptor's path (`utimes`): the access and modification times, either
/// now (`UTIME_NOW`, or no times) or left as they are (`UTIME_OMIT`, read back with `stat`). A
/// descriptor no `open` gave (a socket, a pipe) has no path: ENOSYS, as the system answers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn futimens(fd: c_int, times: *const libc::timespec) -> c_int {
    let Some(mut path) = paths().get(&fd).cloned() else {
        return unsafe { fail(libc::ENOSYS) };
    };
    path.push(0);
    let path = path.as_ptr().cast::<c_char>();
    if times.is_null() {
        return unsafe { utimes(path, ptr::null()) };
    }
    // SAFETY: the caller's two timespecs.
    let given = unsafe { [*times, *times.add(1)] };
    if given.iter().all(|time| time.tv_nsec == UTIME_NOW) {
        return unsafe { utimes(path, ptr::null()) };
    }
    let mut status = core::mem::MaybeUninit::<libc::stat>::zeroed();
    if given.iter().any(|time| time.tv_nsec == UTIME_OMIT || time.tv_nsec == UTIME_NOW) && unsafe { stat(path, status.as_mut_ptr()) } != 0 {
        return -1;
    }
    // SAFETY: zeroed, and filled where a time is kept.
    let status = unsafe { status.assume_init() };
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut now) };
    let kept = [(status.st_atime, status.st_atime_nsec), (status.st_mtime, status.st_mtime_nsec)];
    let mut values = [libc::timeval { tv_sec: 0, tv_usec: 0 }; 2];
    for (index, time) in given.iter().enumerate() {
        let (seconds, nanoseconds) = match time.tv_nsec {
            UTIME_OMIT => kept[index],
            UTIME_NOW => (now.tv_sec, now.tv_nsec),
            nanoseconds => (time.tv_sec, nanoseconds),
        };
        values[index] = libc::timeval { tv_sec: seconds, tv_usec: (nanoseconds / 1000) as libc::suseconds_t };
    }
    unsafe { utimes(path, values.as_ptr()) }
}

// -------------------------------------------------------------------------------------------
// fcntl. A title's libkernel refuses the descriptor flags (F_GETFD, F_SETFD: EINVAL), and with
// them F_DUPFD_CLOEXEC (std's try_clone). Close-on-exec means nothing to a title, which runs no
// other program: setting it is done, and every descriptor reads as having it.

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_fcntl(fd: c_int, command: c_int, argument: usize) -> c_int {
    match command {
        libc::F_SETFD => {
            let result = unsafe { __real_fcntl(fd, command, argument) };
            if result != 0 && unsafe { *__error() } == libc::EINVAL { 0 } else { result }
        }
        libc::F_GETFD => {
            let result = unsafe { __real_fcntl(fd, command, argument) };
            if result < 0 && unsafe { *__error() } == libc::EINVAL { libc::FD_CLOEXEC } else { result }
        }
        // mio clones its kqueue so (`Registry::try_clone`), as tokio's I/O driver starts.
        libc::F_DUPFD | libc::F_DUPFD_CLOEXEC => unsafe { duplicate(fd, argument) },
        _ => unsafe { __real_fcntl(fd, command, argument) },
    }
}

/// F_DUPFD: a duplicate of `fd` numbered `lowest` or above. Where a title's libkernel refuses
/// the command (EINVAL), `dup`, whose lowest free number is above the standard streams. Where
/// it refuses that too (a kqueue: EPERM), the same descriptor, held once more: `__wrap_close`
/// closes it when its last holder does. mio's clone of its kqueue needs no more than that.
unsafe fn duplicate(fd: c_int, lowest: usize) -> c_int {
    let refused = || matches!(unsafe { *__error() }, libc::EINVAL | libc::EPERM);
    // A copy keeps the descriptor's path.
    let copied = |copy: c_int| {
        if copy >= 0 {
            let path = paths().get(&fd).cloned();
            if let Some(path) = path {
                paths().insert(copy, path);
            }
        }
        copy
    };
    let copy = unsafe { __real_fcntl(fd, libc::F_DUPFD, lowest) };
    if copy >= 0 || !refused() {
        return copied(copy);
    }
    let copy = unsafe { dup(fd) };
    if copy >= 0 || !refused() {
        return copied(copy);
    }
    *shared().entry(fd).or_insert(0) += 1;
    fd
}

/// The descriptors `duplicate` handed out again, by how many more holders each has.
fn shared() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<c_int, usize>> {
    static SHARED: std::sync::Mutex<std::collections::BTreeMap<c_int, usize>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
    SHARED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `close(2)`, which leaves a descriptor `duplicate` shared open until its last holder closes it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_close(fd: c_int) -> c_int {
    {
        let mut shared = shared();
        if let Some(holders) = shared.get_mut(&fd) {
            *holders -= 1;
            if *holders == 0 {
                shared.remove(&fd);
            }
            return 0;
        }
    }
    paths().remove(&fd);
    unsafe { __real_close(fd) }
}

/// `flags`' O_NONBLOCK (or SOCK_NONBLOCK, `nonblocking`) set on `fd`, or the error's number.
/// Close-on-exec is no flag a title keeps (`__wrap_fcntl`). A socket accepted from a
/// non-blocking listener is one already (FreeBSD's accept keeps the listener's flag); where a
/// title's libkernel refuses F_SETFL on a socket, FIONBIO sets it.
unsafe fn apply_flags(fd: c_int, flags: c_int, nonblocking: c_int) -> Result<(), c_int> {
    if flags & nonblocking == 0 {
        return Ok(());
    }
    let current = unsafe { __real_fcntl(fd, libc::F_GETFL, 0) };
    if current >= 0 && current & libc::O_NONBLOCK != 0 {
        return Ok(());
    }
    if current >= 0 && unsafe { __real_fcntl(fd, libc::F_SETFL, (current | libc::O_NONBLOCK) as usize) } == 0 {
        return Ok(());
    }
    let mut on: c_int = 1;
    if unsafe { ioctl(fd, libc::FIONBIO, &mut on) } == 0 {
        return Ok(());
    }
    Err(unsafe { *__error() })
}

// -------------------------------------------------------------------------------------------
// What neither the modules nor the platform layer give a title.

/// FreeBSD's `kern.arandom` (`CTL_KERN`, `KERN_ARND`): up to 256 random bytes a call.
unsafe fn random_bytes(buffer: *mut u8, length: usize) -> Result<(), c_int> {
    const NAME: [c_int; 2] = [1, 37];
    let mut done = 0;
    while done < length {
        let mut chunk = (length - done).min(256);
        if unsafe { sysctl(NAME.as_ptr(), 2, buffer.add(done).cast(), &mut chunk, ptr::null(), 0) } != 0 {
            return Err(unsafe { *__error() });
        }
        if chunk == 0 {
            return Err(libc::EIO);
        }
        done += chunk;
    }
    Ok(())
}

/// `getrandom(2)` (FreeBSD 12's, which the getrandom crate calls for rustls and ring).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getrandom(buffer: *mut c_void, length: usize, _flags: u32) -> isize {
    match unsafe { random_bytes(buffer.cast(), length) } {
        Ok(()) => length as isize,
        Err(error) => unsafe { fail(error) as isize },
    }
}

/// `getentropy(3)` (FreeBSD 12's, which aws-lc seeds from).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getentropy(buffer: *mut c_void, length: usize) -> c_int {
    if length > 256 {
        return unsafe { fail(libc::EIO) };
    }
    match unsafe { random_bytes(buffer.cast(), length) } {
        Ok(()) => 0,
        Err(error) => unsafe { fail(error) },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn accept4(fd: c_int, address: *mut libc::sockaddr, length: *mut libc::socklen_t, flags: c_int) -> c_int {
    let accepted = unsafe { accept(fd, address, length) };
    if accepted < 0 {
        return accepted;
    }
    match unsafe { apply_flags(accepted, flags, libc::SOCK_NONBLOCK) } {
        Ok(()) => accepted,
        Err(error) => {
            unsafe { __wrap_close(accepted) };
            unsafe { fail(error) }
        }
    }
}

/// `socket(2)` with SOCK_NONBLOCK and SOCK_CLOEXEC in its type, as mio asks: where a title's
/// libkernel refuses them there, the socket is made without them and they are set afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int {
    let fd = unsafe { __real_socket(domain, kind, protocol) };
    let flags = kind & (libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC);
    if fd >= 0 || flags == 0 || unsafe { *__error() } != libc::EINVAL {
        return fd;
    }
    let fd = unsafe { __real_socket(domain, kind & !flags, protocol) };
    if fd < 0 {
        return fd;
    }
    match unsafe { apply_flags(fd, flags, libc::SOCK_NONBLOCK) } {
        Ok(()) => fd,
        Err(error) => {
            unsafe { __wrap_close(fd) };
            unsafe { fail(error) }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pipe2(fds: *mut c_int, flags: c_int) -> c_int {
    if unsafe { pipe(fds) } != 0 {
        return -1;
    }
    for index in 0..2 {
        let fd = unsafe { *fds.add(index) };
        if let Err(error) = unsafe { apply_flags(fd, flags, libc::O_NONBLOCK) } {
            unsafe {
                __wrap_close(*fds);
                __wrap_close(*fds.add(1));
            }
            return unsafe { fail(error) };
        }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pthread_setname_np(thread: libc::pthread_t, name: *const c_char) -> c_int {
    unsafe { pthread_set_name_np(thread, name) };
    0
}

/// No module is listed: a title's backtraces go unsymbolized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dl_iterate_phdr(_callback: *mut c_void, _data: *mut c_void) -> c_int {
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn isatty(_fd: c_int) -> c_int {
    unsafe { fail(libc::ENOTTY) };
    0
}

// A title runs no other process, owns its files as its one user, and has no FIFOs, hard links
// or local sockets' peers: std's and libc++'s calls for them, which no module gives a title
// (only libkernel_sys's and libScePosixForWebKit's stubs name them, and a title's imports of
// those are null), are refused. A link that keeps every section, as RADV's does, keeps their
// callers.

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fork() -> libc::pid_t {
    unsafe { fail(libc::ENOSYS) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn setsid() -> libc::pid_t {
    unsafe { fail(libc::EPERM) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn setpgid(_process: libc::pid_t, _group: libc::pid_t) -> c_int {
    unsafe { fail(libc::EPERM) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn setgid(_group: libc::gid_t) -> c_int {
    unsafe { fail(libc::EPERM) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chroot(_path: *const c_char) -> c_int {
    unsafe { fail(libc::EPERM) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chown(_path: *const c_char, _user: libc::uid_t, _group: libc::gid_t) -> c_int {
    unsafe { fail(libc::EPERM) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lchown(_path: *const c_char, _user: libc::uid_t, _group: libc::gid_t) -> c_int {
    unsafe { fail(libc::EPERM) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fchown(_fd: c_int, _user: libc::uid_t, _group: libc::gid_t) -> c_int {
    unsafe { fail(libc::EPERM) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn link(_from: *const c_char, _to: *const c_char) -> c_int {
    unsafe { fail(libc::ENOTSUP) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linkat(_from_directory: c_int, _from: *const c_char, _to_directory: c_int, _to: *const c_char, _flags: c_int) -> c_int {
    unsafe { fail(libc::ENOTSUP) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mkfifo(_path: *const c_char, _mode: libc::mode_t) -> c_int {
    unsafe { fail(libc::ENOTSUP) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getpeereid(_fd: c_int, _user: *mut libc::uid_t, _group: *mut libc::gid_t) -> c_int {
    unsafe { fail(libc::ENOTSUP) }
}

/// `pathconf(2)`'s name and path limits, FreeBSD's (`NAME_MAX`, `PATH_MAX`), which libc++'s
/// `std::filesystem` asks for; only libkernel_sys's stub names the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pathconf(_path: *const c_char, name: c_int) -> libc::c_long {
    match name {
        libc::_PC_NAME_MAX => 255,
        libc::_PC_PATH_MAX => libc::PATH_MAX as libc::c_long,
        _ => unsafe { fail(libc::EINVAL) as libc::c_long },
    }
}

/// `dup3(2)`, as `dup2` (close-on-exec means nothing to a title), keeping the descriptor's path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dup3(fd: c_int, target: c_int, _flags: c_int) -> c_int {
    if fd == target {
        return unsafe { fail(libc::EINVAL) };
    }
    let copy = unsafe { dup2(fd, target) };
    if copy >= 0 {
        let path = paths().get(&fd).cloned();
        match path {
            Some(path) => paths().insert(copy, path),
            None => paths().remove(&copy),
        };
    }
    copy
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fchownat(_directory: c_int, _path: *const c_char, _user: libc::uid_t, _group: libc::gid_t, _flags: c_int) -> c_int {
    unsafe { fail(libc::EPERM) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn symlinkat(_target: *const c_char, _directory: c_int, _path: *const c_char) -> c_int {
    unsafe { fail(libc::ENOTSUP) }
}

/// The kernel environment (sysinfo reads the machine's identity there) is not a title's.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kenv(_action: c_int, _name: *const c_char, _value: *mut c_char, _length: c_int) -> c_int {
    unsafe { fail(libc::EPERM) }
}

/// `write(2)`, which copies what a title writes to its standard output and error to the kernel
/// log (klogsrv) before writing it where the descriptor leads: a title has no terminal, so its
/// messages and logs reach nothing else until it redirects them (the service's log file). A write
/// to them that reaches nothing (EBADF) is done: the copy was the reader's.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_write(fd: c_int, buffer: *const c_void, length: usize) -> isize {
    if (fd == libc::STDOUT_FILENO || fd == libc::STDERR_FILENO) && !buffer.is_null() && length > 0 {
        // SAFETY: the caller's buffer of `length` bytes.
        let bytes = unsafe { core::slice::from_raw_parts(buffer.cast::<u8>(), length) };
        let mut line = [0u8; 1024];
        for chunk in bytes.chunks(line.len() - 1) {
            let mut used = 0;
            for &byte in chunk.iter().filter(|&&byte| byte != 0) {
                line[used] = byte;
                used += 1;
            }
            line[used] = 0;
            unsafe { sceKernelDebugOutText(0, line.as_ptr().cast()) };
        }
    }
    let written = unsafe { __real_write(fd, buffer, length) };
    if written < 0 && (fd == libc::STDOUT_FILENO || fd == libc::STDERR_FILENO) && unsafe { *__error() } == libc::EBADF {
        return length as isize;
    }
    written
}

/// `exit(3)`, which a title may not make (the console stops it with SIGSYS): the code goes to the
/// kernel log, and the calling thread stays idle until the title is closed from the PS menu.
/// title/link.sh wraps `exit` and `_exit`, for C and Rust (`std::process::exit`) alike.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_exit(code: c_int) -> ! {
    let line = std::format!("[title-rt] exit({code}): a title may not exit; this thread stays idle\n");
    if let Ok(text) = std::ffi::CString::new(line) {
        unsafe { sceKernelDebugOutText(0, text.as_ptr()) };
    }
    loop {
        unsafe { sceKernelUsleep(60_000_000) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap__exit(code: c_int) -> ! {
    unsafe { __wrap_exit(code) }
}

/// A title is its own process group's only process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getpgrp() -> libc::pid_t {
    unsafe { getpid() }
}

/// `faccessat(2)` on the platform's `access`, the path resolved as its `*at` calls resolve one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn faccessat(directory: c_int, path: *const c_char, mode: c_int, _flags: c_int) -> c_int {
    let mut resolved = [0 as c_char; 1024];
    if unsafe { ps5p_resolve_at(directory, path, resolved.as_mut_ptr(), resolved.len()) } != 0 {
        return -1;
    }
    unsafe { access(resolved.as_ptr(), mode) }
}

/// `/data` holds no symbolic links (`readlink`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn readlinkat(_directory: c_int, _path: *const c_char, _buffer: *mut c_char, _size: usize) -> isize {
    unsafe { fail(libc::EINVAL) as isize }
}

/// Advice the kernel may ignore, as here.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn posix_fadvise(_fd: c_int, _offset: libc::off_t, _length: libc::off_t, _advice: c_int) -> c_int {
    0
}

/// A title runs no other process, so no mapping is inherited (aws-lc's fork detection then
/// stays off, which it allows for).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn minherit(_address: *mut c_void, _length: usize, _inherit: c_int) -> c_int {
    unsafe { fail(libc::ENOSYS) }
}

/// No load average reaches a title.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getloadavg(_loads: *mut f64, _count: c_int) -> c_int {
    -1
}

// A title's one user has no password or group database to list (sysinfo's users).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn setpwent() {}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn endpwent() {}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getpwent() -> *mut c_void {
    ptr::null_mut()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn setgrent() {}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn endgrent() {}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getgrent() -> *mut c_void {
    ptr::null_mut()
}

/// No such group: 0, with no entry.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getgrgid_r(_group: libc::gid_t, _entry: *mut c_void, _buffer: *mut c_char, _size: usize, result: *mut *mut c_void) -> c_int {
    unsafe { *result = ptr::null_mut() };
    0
}

/// The user's groups: the one given.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getgrouplist(_user: *const c_char, group: libc::gid_t, groups: *mut libc::gid_t, count: *mut c_int) -> c_int {
    let room = unsafe { *count };
    unsafe { *count = 1 };
    if room < 1 {
        return -1;
    }
    unsafe { *groups = group };
    0
}

// FreeBSD 11's versioned file-system calls (title/link.sh binds `statfs@FBSD_1.0` and the rest to
// these): no module gives a title `statfs`, `fstatfs` or `getmntinfo`, nor `mknodat`.

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_title_statfs(_path: *const c_char, _buffer: *mut c_void) -> c_int {
    unsafe { fail(libc::ENOSYS) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_title_fstatfs(_fd: c_int, _buffer: *mut c_void) -> c_int {
    unsafe { fail(libc::ENOSYS) }
}

/// No mounted file systems listed: 0 of them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_title_getmntinfo(list: *mut *mut c_void, _mode: c_int) -> c_int {
    unsafe { *list = ptr::null_mut() };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ps5_title_mknodat(_directory: c_int, _path: *const c_char, _mode: libc::mode_t, _device: libc::dev_t) -> c_int {
    unsafe { fail(libc::ENOTSUP) }
}

/// `mkstemp(3)` on the platform's `mkstemps` (the RADV recipe binds that name): RADV's ACO
/// makes its temporary files so, where it prints shaders. (This SDK pin's platform layer has no
/// `mkstemp`; title/link.sh leaves a later one's out.)
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mkstemp(template: *mut c_char) -> c_int {
    unsafe { mkstemps(template, 0) }
}

/// `/data` holds no symbolic links a title could read: every path is no link. (This SDK pin's
/// platform layer has none; title/link.sh leaves a later one's out.)
#[unsafe(no_mangle)]
pub unsafe extern "C" fn readlink(_path: *const c_char, _buffer: *mut c_char, _size: usize) -> isize {
    unsafe { fail(libc::EINVAL) as isize }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn symlink(_target: *const c_char, _path: *const c_char) -> c_int {
    unsafe { fail(libc::ENOTSUP) }
}

/// The title's working directory: titles may not change it (WoWee), and libc's own `getcwd`
/// reaches a module titles are not given.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getcwd(buffer: *mut c_char, size: usize) -> *mut c_char {
    const ROOT: &[u8] = b"/\0";
    if buffer.is_null() || size < ROOT.len() {
        unsafe { fail(libc::ERANGE) };
        return ptr::null_mut();
    }
    unsafe { ptr::copy_nonoverlapping(ROOT.as_ptr().cast(), buffer, ROOT.len()) };
    buffer
}

/// `realpath(3)` without symbolic links (`readlink`): `path` made absolute against `/` and its
/// `.` and `..` resolved, which must exist. libc's own reaches a module titles are not given.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn realpath(path: *const c_char, resolved: *mut c_char) -> *mut c_char {
    if path.is_null() {
        unsafe { fail(libc::EINVAL) };
        return ptr::null_mut();
    }
    // SAFETY: the caller's NUL-terminated path.
    let mut full = absolute(None, unsafe { CStr::from_ptr(path) }.to_bytes());
    full.push(0);
    if full.len() > libc::PATH_MAX as usize {
        unsafe { fail(libc::ENAMETOOLONG) };
        return ptr::null_mut();
    }
    let mut status = core::mem::MaybeUninit::<libc::stat>::zeroed();
    if unsafe { stat(full.as_ptr().cast(), status.as_mut_ptr()) } != 0 {
        return ptr::null_mut();
    }
    let out = if resolved.is_null() { unsafe { malloc(libc::PATH_MAX as usize) }.cast::<c_char>() } else { resolved };
    if out.is_null() {
        unsafe { fail(libc::ENOMEM) };
        return ptr::null_mut();
    }
    unsafe { ptr::copy_nonoverlapping(full.as_ptr().cast(), out, full.len()) };
    out
}

// -------------------------------------------------------------------------------------------
// Name resolution, IPv4. The modules' getaddrinfo is libScePosixForWebKit's, which titles are
// not given, and the platform layer's refuses every name (title/link.sh leaves it out).
// Numeric addresses are read; names go to the console's resolver (libSceNet).

/// `name`'s IPv4 address, in network order, from the console's resolver; none where it gives
/// none (no name server, no such name).
unsafe fn resolve_name(name: &CStr) -> Option<u32> {
    static POOL: std::sync::OnceLock<c_int> = std::sync::OnceLock::new();
    // A second sceNetInit answers that the library is ready, which serves as well.
    let pool = *POOL.get_or_init(|| unsafe {
        sceNetInit();
        sceNetPoolCreate(c"magnitude-resolver".as_ptr(), 16 << 10, 0)
    });
    if pool < 0 {
        return None;
    }
    let resolver = unsafe { sceNetResolverCreate(c"magnitude".as_ptr(), pool, 0) };
    if resolver < 0 {
        return None;
    }
    let mut address = 0u32;
    // Zero timeout and retries: the resolver's own.
    let result = unsafe { sceNetResolverStartNtoa(resolver, name.as_ptr(), &mut address, 0, 0, 0) };
    unsafe { sceNetResolverDestroy(resolver) };
    (result >= 0).then_some(address)
}

const EAI_NONAME: c_int = 8;
const EAI_FAMILY: c_int = 5;
const EAI_SERVICE: c_int = 9;
const EAI_MEMORY: c_int = 6;
const AI_PASSIVE: c_int = 1;

/// One allocation: the addrinfo, then its sockaddr_in, freed together by `freeaddrinfo`.
#[repr(C)]
struct Answer {
    info: libc::addrinfo,
    address: libc::sockaddr_in,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getaddrinfo(node: *const c_char, service: *const c_char, hints: *const libc::addrinfo, result: *mut *mut libc::addrinfo) -> c_int {
    let hints = if hints.is_null() { None } else { Some(unsafe { &*hints }) };
    if hints.is_some_and(|hints| hints.ai_family != libc::AF_UNSPEC && hints.ai_family != libc::AF_INET) {
        return EAI_FAMILY;
    }
    // In network order, as `in_addr` holds it.
    let loopback = u32::from_ne_bytes([127, 0, 0, 1]);
    let host: u32 = if node.is_null() {
        if hints.is_some_and(|hints| hints.ai_flags & AI_PASSIVE != 0) { 0 } else { loopback }
    } else {
        // SAFETY: the caller's NUL-terminated name.
        let name = unsafe { CStr::from_ptr(node) };
        match name.to_str().ok().and_then(|text| text.parse::<core::net::Ipv4Addr>().ok()) {
            Some(address) => u32::from_ne_bytes(address.octets()),
            None if name.to_bytes() == b"localhost" => loopback,
            None => match unsafe { resolve_name(name) } {
                Some(address) => address,
                None => return EAI_NONAME,
            },
        }
    };
    let port: u16 = if service.is_null() {
        0
    } else {
        // SAFETY: the caller's NUL-terminated service.
        match unsafe { CStr::from_ptr(service) }.to_str().ok().and_then(|text| text.parse().ok()) {
            Some(port) => port,
            None => return EAI_SERVICE,
        }
    };
    let answer = unsafe { malloc(core::mem::size_of::<Answer>()) }.cast::<Answer>();
    if answer.is_null() {
        return EAI_MEMORY;
    }
    // SAFETY: a fresh allocation of an Answer, all of it set from zero.
    unsafe {
        ptr::write_bytes(answer, 0, 1);
        let answer = &mut *answer;
        answer.address.sin_len = core::mem::size_of::<libc::sockaddr_in>() as u8;
        answer.address.sin_family = libc::AF_INET as libc::sa_family_t;
        answer.address.sin_port = port.to_be();
        answer.address.sin_addr = libc::in_addr { s_addr: host };
        answer.info.ai_family = libc::AF_INET;
        answer.info.ai_socktype = hints.map_or(0, |hints| hints.ai_socktype);
        answer.info.ai_protocol = hints.map_or(0, |hints| hints.ai_protocol);
        answer.info.ai_addrlen = core::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        answer.info.ai_addr = (&raw mut answer.address).cast();
        *result = &raw mut answer.info;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn freeaddrinfo(info: *mut libc::addrinfo) {
    // The addrinfo heads its Answer's allocation.
    unsafe { free(info.cast()) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn gai_strerror(code: c_int) -> *const c_char {
    match code {
        EAI_NONAME => c"the console's resolver does not resolve the name".as_ptr(),
        EAI_FAMILY => c"only IPv4 resolves in a PS5 title".as_ptr(),
        EAI_SERVICE => c"the service is no port number".as_ptr(),
        EAI_MEMORY => c"no memory for the answer".as_ptr(),
        _ => c"name resolution failed".as_ptr(),
    }
}
