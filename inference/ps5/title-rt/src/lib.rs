//! Rust's FreeBSD std as a PS5 title (`inference/ps5/README.md`, "M3, the server as a title").
//!
//! A title calls the system through its modules: libkernel, libSceLibcInternal and its own
//! `libc.prx`. Its code may not make a system call itself (the console stops it with
//! `SYSTEM_ILLEGAL_FUNCTION_CALL`), so nothing here does. A title builds libc in FreeBSD 11's
//! layouts, the modules' own (`title/build.sh`), and links PS5_Vulkan's RADV recipe, whose
//! platform layer gives the libc functions no module gives a title, to Rust and RADV's C alike
//! (`title/link.sh`). This crate gives the rest:
//!
//! - forwarders to libkernel's `stat`, `lstat`, `fstat` and `kevent`, which `title/link.sh`
//!   binds the FreeBSD 11 versions' names to (`stat@FBSD_1.0`), and `readdir_r` on the
//!   platform's `readdir`;
//! - `fcntl`, `socket` and `close` wrapped around a title's refusals (descriptor flags, copies
//!   of a kqueue, socket flags);
//! - `getrandom` and `getentropy` from `kern.arandom`, `accept4`, `pipe2`, `getaddrinfo`
//!   (numeric, or the console's resolver), and the rest in `console`;
//! - thread stacks in direct memory (`threads`), and C and C++ thread-local objects with their
//!   destructors under one owner of a thread's exit (`tls`);
//! - a Rust global allocator whose large blocks are direct memory of their own, returned to the
//!   system when freed (`allocator`);
//! - the title heap, over the platform's dlmalloc, in segments it returns as soon as they are
//!   empty (`heap`), and the CPU's direct memory from the top of the pool, the GPU's (RADV's) from
//!   the bottom (`direct`).

mod path;

#[cfg(target_vendor = "sie")]
mod allocator;
#[cfg(target_vendor = "sie")]
mod console;
#[cfg(target_vendor = "sie")]
mod direct;
#[cfg(target_vendor = "sie")]
mod heap;
#[cfg(target_vendor = "sie")]
mod threads;
#[cfg(target_vendor = "sie")]
mod tls;

#[cfg(target_vendor = "sie")]
pub use allocator::{call_sites as allocator_call_sites, call_sites_by as allocator_call_sites_by, figures as allocator_figures, Allocator, Figures as AllocatorFigures, DIRECT_FROM, SIZES as ALLOCATOR_SIZES};
#[cfg(target_vendor = "sie")]
pub use console::descriptor_census;
#[cfg(target_vendor = "sie")]
pub use heap::{heap_live, heap_sizes, heap_trim};
