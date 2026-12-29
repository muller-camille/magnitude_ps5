//! C and C++ thread-local storage for a title: emulated TLS (`__emutls_get_address`) and the
//! destructors of `thread_local` objects (`__cxa_thread_atexit_impl`), with one owner of a
//! thread's exit.
//!
//! A title's C and C++ have no ELF TLS: the compiler emulates it, each `thread_local` object being
//! one each thread allocates at its first use. Clang's builtins, which PS5_Vulkan's RADV recipe
//! links for it, keep a thread's objects under a pthread key whose destructor frees them in the
//! first round of a thread's key destructors (that build delays it no round), and the platform
//! layer runs the objects' C++ destructors from a key of its own (its `cxa.c`). Whichever key's
//! destructor runs first decides: where the builtins' ran first, the C++ destructors then ran on
//! freed memory. The chat templates' `thread_local std::vector` of tool relaxations was destroyed
//! so as a tokio thread ended, reading through a freed block's links (a fault at
//! 0xffffffffffffffe0, 2026-12-13).
//!
//! Here both are one record per thread under one key: at the thread's exit its destructors run,
//! last registered first and those registered meanwhile too, while every object is still
//! allocated; then the objects are freed. Nothing here allocates through Rust's allocator, which
//! may itself be C that keeps thread-local objects: every block is libc's `malloc` (the platform
//! heap, `title/link.sh`), which keeps none.
//!
//! A title never exits (`console`'s `exit` stays idle), so the main thread's destructors never
//! run, as with any process's `exit`, which runs no key destructors.

use core::ffi::{c_int, c_void};
use core::ptr;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// Clang's `__emutls_control`: what the compiler emits for each emulated `thread_local` object.
#[repr(C)]
pub struct Control {
    size: usize,
    align: usize,
    /// The object's index among a thread's, from 1; 0 until one is given (the union's `index`
    /// member: its `address` member is for a single-threaded build).
    index: AtomicUsize,
    /// The object's initial bytes, or null where they are zero.
    value: *const u8,
}

/// A destructor `__cxa_thread_atexit_impl` was given, in a list newest first.
struct Destructor {
    run: unsafe extern "C" fn(*mut c_void),
    object: *mut c_void,
    next: *mut Destructor,
}

/// A thread's objects, by index less one (null where the thread has not used one), and its
/// destructors.
struct Thread {
    objects: *mut *mut c_void,
    capacity: usize,
    destructors: *mut Destructor,
}

/// The key every thread's record is under, whose destructor is the thread's exit here.
fn key() -> libc::pthread_key_t {
    static KEY: OnceLock<libc::pthread_key_t> = OnceLock::new();
    *KEY.get_or_init(|| {
        let mut key = 0;
        // SAFETY: an output this frame owns, and a destructor for this module's records.
        match unsafe { libc::pthread_key_create(&mut key, Some(exit)) } {
            0 => key,
            error => panic!("invariant violated: no key for thread-local storage (error {error})"),
        }
    })
}

/// The calling thread's record, made at its first use; null where no memory was left.
fn thread() -> *mut Thread {
    let key = key();
    // SAFETY: this module's key, whose values are its records.
    let thread = unsafe { libc::pthread_getspecific(key) }.cast::<Thread>();
    if !thread.is_null() {
        return thread;
    }
    // SAFETY: a zeroed record is an empty one.
    let thread = unsafe { libc::calloc(1, core::mem::size_of::<Thread>()) }.cast::<Thread>();
    // SAFETY: the record just made, this thread's own.
    if !thread.is_null() && unsafe { libc::pthread_setspecific(key, thread.cast()) } != 0 {
        unsafe { libc::free(thread.cast()) };
        return ptr::null_mut();
    }
    thread
}

/// The index `control`'s object has in every thread, given at its first use in any.
fn index(control: &Control) -> usize {
    let index = control.index.load(Ordering::Acquire);
    if index != 0 {
        return index;
    }
    static NEXT: Mutex<usize> = Mutex::new(0);
    let mut next = NEXT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let index = control.index.load(Ordering::Acquire);
    if index != 0 {
        return index;
    }
    *next += 1;
    control.index.store(*next, Ordering::Release);
    *next
}

/// The calling thread's copy of `control`'s object, made with its initial bytes at its first use;
/// null where no memory was left (as Clang's builtins abort there).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __emutls_get_address(control: *mut Control) -> *mut c_void {
    // SAFETY: the compiler's control of a thread-local object, which lives as long as the program.
    let control = unsafe { &*control };
    let index = index(control);
    let thread = thread();
    if thread.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: the calling thread's record, which only it reads or changes.
    let thread = unsafe { &mut *thread };
    if index > thread.capacity {
        let capacity = (index + 15) & !15;
        // SAFETY: the record's array (or null), grown to `capacity` entries, the new ones null.
        let objects = unsafe { libc::realloc(thread.objects.cast(), capacity * core::mem::size_of::<*mut c_void>()) }.cast::<*mut c_void>();
        if objects.is_null() {
            return ptr::null_mut();
        }
        unsafe { ptr::write_bytes(objects.add(thread.capacity), 0, capacity - thread.capacity) };
        thread.objects = objects;
        thread.capacity = capacity;
    }
    // SAFETY: an entry of the array, `index` being at most its capacity.
    let slot = unsafe { &mut *thread.objects.add(index - 1) };
    if slot.is_null() {
        let align = control.align.max(core::mem::size_of::<*mut c_void>());
        let mut object = ptr::null_mut();
        // SAFETY: an output this frame owns, at a power-of-two alignment (the compiler's, at least
        // a pointer's).
        if unsafe { libc::posix_memalign(&mut object, align, control.size.max(1)) } != 0 {
            return ptr::null_mut();
        }
        // SAFETY: `size` bytes just allocated, filled from the initial bytes or with zeros.
        unsafe {
            match control.value.is_null() {
                true => ptr::write_bytes(object.cast::<u8>(), 0, control.size),
                false => ptr::copy_nonoverlapping(control.value, object.cast::<u8>(), control.size),
            }
        }
        *slot = object;
    }
    *slot
}

/// Runs `destructor` on `object` when the calling thread exits: 0, or -1 where no memory was left.
/// libc++abi registers every `thread_local` object's destructor here, at the object's first use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __cxa_thread_atexit_impl(destructor: unsafe extern "C" fn(*mut c_void), object: *mut c_void, _dso: *mut c_void) -> c_int {
    let thread = thread();
    // SAFETY: a block for one entry.
    let entry = unsafe { libc::malloc(core::mem::size_of::<Destructor>()) }.cast::<Destructor>();
    if thread.is_null() || entry.is_null() {
        unsafe { libc::free(entry.cast()) };
        return -1;
    }
    // SAFETY: the entry just allocated, and the calling thread's record.
    unsafe {
        entry.write(Destructor { run: destructor, object, next: (*thread).destructors });
        (*thread).destructors = entry;
    }
    0
}

/// A thread's exit: its destructors, newest first and any they register, while its objects are
/// allocated; then its objects and its record freed.
unsafe extern "C" fn exit(thread: *mut c_void) {
    let key = key();
    let thread = thread.cast::<Thread>();
    // The record stays the thread's while its destructors run: one may use a thread-local object,
    // or register another destructor.
    // SAFETY: this module's key and record.
    unsafe { libc::pthread_setspecific(key, thread.cast()) };
    loop {
        // SAFETY: the exiting thread's record, which only it reads or changes.
        let entry = unsafe { (*thread).destructors };
        if entry.is_null() {
            break;
        }
        // SAFETY: an entry `__cxa_thread_atexit_impl` made, taken off the list before it runs.
        unsafe {
            (*thread).destructors = (*entry).next;
            ((*entry).run)((*entry).object);
            libc::free(entry.cast());
        }
    }
    // SAFETY: as above; nothing of the thread's runs after this.
    unsafe {
        libc::pthread_setspecific(key, ptr::null());
        for index in 0..(*thread).capacity {
            libc::free((*(*thread).objects.add(index)).cast());
        }
        libc::free((*thread).objects.cast());
        libc::free(thread.cast());
    }
}
