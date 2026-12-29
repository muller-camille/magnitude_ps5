//! Thread stacks in direct memory. libkernel takes a thread's stack from flexible memory, 448 MiB
//! for the whole title, which a server's threads exhaust (the service's are 9 MiB each:
//! `seismic_threads::STACK_BYTES`), and a thread that cannot get one is never started (tokio's
//! blocking pool then waits on it for ever). PS5_Vulkan's platform layer moves only stacks under
//! 2 MiB. These wraps (title/link.sh keeps the RADV recipe's `--wrap` of `pthread_create`,
//! `pthread_join` and `pthread_detach`, and these definitions take the platform's place) give
//! every thread its stack from the title's heap, which is direct memory (12 GiB), of the size
//! asked for and at least 2 MiB, above a guard page made inaccessible. The guard's size is in the
//! thread's attributes too, where std looks for it as each thread starts (it refuses a thread
//! without one: "there is no guard page"). A thread that places its own stack is created as asked.
//!
//! A stack is freed once its thread has ended: `pthread_join` frees it, and a detached thread's
//! is freed by a reaper thread that joins it once its start routine has returned (or it called
//! `pthread_exit`): such threads are created joinable, so the reaper can, and are detached for the
//! caller as asked. A few freed stacks are kept for the next threads. Each thread starts with its
//! creator's MXCSR, as the platform's do.

use core::ffi::{c_int, c_void};
use core::ptr;
use std::sync::{Condvar, Mutex, PoisonError};

type Start = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type Attributes = libc::pthread_attr_t;

extern "C" {
    fn __real_pthread_create(thread: *mut libc::pthread_t, attributes: *const Attributes, start: Start, argument: *mut c_void) -> c_int;
    fn __real_pthread_join(thread: libc::pthread_t, value: *mut *mut c_void) -> c_int;
    fn __real_pthread_detach(thread: libc::pthread_t) -> c_int;
    fn __real_pthread_attr_getguardsize(attributes: *const Attributes, size: *mut usize) -> c_int;
    fn pthread_attr_init(attributes: *mut Attributes) -> c_int;
    fn pthread_attr_destroy(attributes: *mut Attributes) -> c_int;
    fn pthread_attr_getstackaddr(attributes: *const Attributes, address: *mut *mut c_void) -> c_int;
    fn pthread_attr_getstacksize(attributes: *const Attributes, size: *mut usize) -> c_int;
    fn pthread_attr_setstack(attributes: *mut Attributes, address: *mut c_void, size: usize) -> c_int;
    fn pthread_attr_setguardsize(attributes: *mut Attributes, size: usize) -> c_int;
    fn pthread_attr_getdetachstate(attributes: *const Attributes, state: *mut c_int) -> c_int;
    fn pthread_attr_setdetachstate(attributes: *mut Attributes, state: c_int) -> c_int;
    fn pthread_attr_getinheritsched(attributes: *const Attributes, value: *mut c_int) -> c_int;
    fn pthread_attr_setinheritsched(attributes: *mut Attributes, value: c_int) -> c_int;
    fn pthread_attr_getschedpolicy(attributes: *const Attributes, value: *mut c_int) -> c_int;
    fn pthread_attr_setschedpolicy(attributes: *mut Attributes, value: c_int) -> c_int;
    fn pthread_attr_getschedparam(attributes: *const Attributes, value: *mut libc::sched_param) -> c_int;
    fn pthread_attr_setschedparam(attributes: *mut Attributes, value: *const libc::sched_param) -> c_int;
    fn pthread_attr_getscope(attributes: *const Attributes, value: *mut c_int) -> c_int;
    fn pthread_attr_setscope(attributes: *mut Attributes, value: c_int) -> c_int;
    fn pthread_key_create(key: *mut libc::pthread_key_t, destructor: Option<unsafe extern "C" fn(*mut c_void)>) -> c_int;
    fn pthread_setspecific(key: libc::pthread_key_t, value: *const c_void) -> c_int;
    fn pthread_equal(a: libc::pthread_t, b: libc::pthread_t) -> c_int;
    fn posix_memalign(memory: *mut *mut c_void, alignment: usize, size: usize) -> c_int;
    fn free(memory: *mut c_void);
    fn sceKernelMprotect(address: *const c_void, length: usize, protection: c_int) -> c_int;
}

/// The least stack a thread gets: the main thread's, as the platform gives.
const LEAST_STACK: usize = 2 << 20;
/// The least stack a thread that asks for a size of its own gets: a leaf thread of
/// `seismic_threads` asks for `LEAF_STACK_BYTES`, 256 KiB, and the storage probe starts as many
/// at once as its window holds reads (up to 512). A size the platform's default attributes hold
/// is no one's asking, and gets [`LEAST_STACK`].
const LEAST_ASKED_STACK: usize = 256 << 10;
/// The console's page: the guard below each stack, and the unit stacks are rounded up to.
const PAGE: usize = 16 << 10;
/// Freed stacks kept for the next threads.
const CACHED: usize = 32;
const PROTECTION_NONE: c_int = 0;
const PROTECTION_READ_WRITE: c_int = 0x1 | 0x2;

/// A stack from the title's heap: the guard page at `low`, then `bytes` of stack.
#[derive(Clone, Copy)]
struct Stack {
    low: *mut u8,
    bytes: usize,
}

impl Stack {
    /// `bytes` of stack (whole pages) above an inaccessible guard page, or none where the heap
    /// has no room.
    fn new(bytes: usize) -> Option<Self> {
        let mut low = ptr::null_mut();
        // SAFETY: an output this frame owns; the alignment is a power of two.
        if unsafe { posix_memalign(&mut low, PAGE, PAGE + bytes) } != 0 {
            return None;
        }
        // A guard that cannot be made is no reason to refuse the thread: its stack is still there.
        // SAFETY: the guard page of the allocation just made.
        unsafe { sceKernelMprotect(low, PAGE, PROTECTION_NONE) };
        Some(Self { low: low.cast(), bytes })
    }

    fn top(&self) -> *mut c_void {
        // SAFETY: within the allocation.
        unsafe { self.low.add(PAGE).cast() }
    }

    /// Back to the heap, its guard page writable again for the heap's own use.
    fn release(self) {
        // SAFETY: the allocation `new` made, whose thread has ended.
        unsafe {
            sceKernelMprotect(self.low.cast(), PAGE, PROTECTION_READ_WRITE);
            free(self.low.cast());
        }
    }
}

/// A thread started on one of these stacks.
struct Record {
    thread: libc::pthread_t,
    stack: Stack,
    start: Start,
    argument: *mut c_void,
    mxcsr: u32,
    detached: bool,
    finished: bool,
}

struct State {
    records: Vec<*mut Record>,
    cache: Vec<Stack>,
    reaper: bool,
}

// SAFETY: the records and stacks are only reached under the state's lock.
unsafe impl Send for State {}

static STATE: Mutex<State> = Mutex::new(State { records: Vec::new(), cache: Vec::new(), reaper: false });
static REAP: Condvar = Condvar::new();
static FINISH_KEY: std::sync::OnceLock<libc::pthread_key_t> = std::sync::OnceLock::new();

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn mxcsr() -> u32 {
    let mut value: u32 = 0;
    // SAFETY: stores the control register into `value`.
    unsafe { core::arch::asm!("stmxcsr [{}]", in(reg) &mut value, options(nostack)) };
    value
}

fn set_mxcsr(value: u32) {
    // SAFETY: loads a value read from the same register on another thread.
    unsafe { core::arch::asm!("ldmxcsr [{}]", in(reg) &value, options(nostack, readonly)) };
}

/// A stack of `bytes`, from the cache where one of that size is there.
fn take_stack(bytes: usize) -> Option<Stack> {
    {
        let mut state = state();
        if let Some(index) = state.cache.iter().position(|stack| stack.bytes == bytes) {
            return Some(state.cache.swap_remove(index));
        }
    }
    Stack::new(bytes)
}

fn give_stack(stack: Stack) {
    let mut state = state();
    if state.cache.len() < CACHED {
        state.cache.push(stack);
    } else {
        drop(state);
        stack.release();
    }
}

/// The thread has ended (its start routine returned, or it called `pthread_exit`): a detached
/// one is the reaper's to join.
unsafe extern "C" fn finished(record: *mut c_void) {
    let _state = state();
    let record = record.cast::<Record>();
    // SAFETY: a record its creator listed, unlisted only after this thread is joined; its fields
    // change only under the state's lock, held here.
    unsafe {
        (*record).finished = true;
        if (*record).detached {
            REAP.notify_one();
        }
    }
}

unsafe extern "C" fn thread_start(record: *mut c_void) -> *mut c_void {
    let fields = record.cast::<Record>();
    // SAFETY: the record `__wrap_pthread_create` made for this thread; these fields are set before
    // the thread starts and never change.
    let (start, argument, value) = unsafe { ((*fields).start, (*fields).argument, (*fields).mxcsr) };
    set_mxcsr(value);
    if let Some(key) = FINISH_KEY.get() {
        unsafe { pthread_setspecific(*key, record) };
    }
    unsafe { start(argument) }
}

/// Joins detached threads once they have finished, and frees their stacks.
unsafe extern "C" fn reaper(_: *mut c_void) -> *mut c_void {
    let mut state = state();
    loop {
        // SAFETY: listed records, alive until unlisted here or by a join.
        let found = state.records.iter().position(|&record| unsafe { (*record).detached && (*record).finished });
        let Some(index) = found else {
            state = REAP.wait(state).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let record = state.records.swap_remove(index);
        drop(state);
        // SAFETY: a finished thread, joinable, that nothing else joins (its caller detached it).
        let record = unsafe { Box::from_raw(record) };
        unsafe { __real_pthread_join(record.thread, ptr::null_mut()) };
        give_stack(record.stack);
        state = self::state();
    }
}

/// The reaper, started once a detached thread is known (with libkernel's own small stack: it is
/// no std thread).
fn ensure_reaper(state: &mut State) {
    if state.reaper {
        return;
    }
    let mut attributes: Attributes = ptr::null_mut();
    let mut thread: libc::pthread_t = 0;
    // SAFETY: attributes this frame owns.
    unsafe {
        pthread_attr_init(&mut attributes);
        pthread_attr_setdetachstate(&mut attributes, libc::PTHREAD_CREATE_DETACHED);
        state.reaper = __real_pthread_create(&mut thread, &attributes, reaper, ptr::null_mut()) == 0;
        pthread_attr_destroy(&mut attributes);
    }
}

/// The stack size the platform's default attributes hold: what a thread that asks for none has.
unsafe fn default_stack_size() -> usize {
    static DEFAULT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);
    let known = DEFAULT.load(core::sync::atomic::Ordering::Relaxed);
    if known != usize::MAX {
        return known;
    }
    let mut attributes: Attributes = unsafe { core::mem::zeroed() };
    let mut size = 0;
    if unsafe { pthread_attr_init(&mut attributes) } == 0 {
        if unsafe { pthread_attr_getstacksize(&attributes, &mut size) } != 0 {
            size = 0;
        }
        unsafe { pthread_attr_destroy(&mut attributes) };
    }
    DEFAULT.store(size, core::sync::atomic::Ordering::Relaxed);
    size
}

/// The stack a thread created with `attributes` gets here (`None`: as asked, the caller's own),
/// whether the caller asked for it detached, and a copy of what else it set.
unsafe fn attributes_for(attributes: *const Attributes, copy: *mut Attributes) -> Option<(usize, bool)> {
    let mut bytes = LEAST_STACK;
    let mut detached = false;
    if !attributes.is_null() {
        let mut address = ptr::null_mut();
        if unsafe { pthread_attr_getstackaddr(attributes, &mut address) } == 0 && !address.is_null() {
            return None;
        }
        let mut size = 0;
        if unsafe { pthread_attr_getstacksize(attributes, &mut size) } == 0 {
            bytes = match size == unsafe { default_stack_size() } {
                true => LEAST_STACK,
                false => size.max(LEAST_ASKED_STACK),
            };
        }
    }
    if unsafe { pthread_attr_init(copy) } != 0 {
        return None;
    }
    if !attributes.is_null() {
        let mut value = 0;
        let mut parameter: libc::sched_param = unsafe { core::mem::zeroed() };
        unsafe {
            if pthread_attr_getdetachstate(attributes, &mut value) == 0 {
                detached = value == libc::PTHREAD_CREATE_DETACHED;
            }
            if pthread_attr_getinheritsched(attributes, &mut value) == 0 {
                pthread_attr_setinheritsched(copy, value);
            }
            if pthread_attr_getschedpolicy(attributes, &mut value) == 0 {
                pthread_attr_setschedpolicy(copy, value);
            }
            if pthread_attr_getschedparam(attributes, &mut parameter) == 0 {
                pthread_attr_setschedparam(copy, &parameter);
            }
            if pthread_attr_getscope(attributes, &mut value) == 0 {
                pthread_attr_setscope(copy, value);
            }
        }
    }
    unsafe { pthread_attr_setdetachstate(copy, libc::PTHREAD_CREATE_JOINABLE) };
    Some((bytes.next_multiple_of(PAGE), detached))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_pthread_create(thread: *mut libc::pthread_t, attributes: *const Attributes, start: Start, argument: *mut c_void) -> c_int {
    let mut copy: Attributes = ptr::null_mut();
    let Some((bytes, detached)) = (unsafe { attributes_for(attributes, &mut copy) }) else {
        return unsafe { __real_pthread_create(thread, attributes, start, argument) };
    };
    FINISH_KEY.get_or_init(|| {
        let mut key = 0;
        // SAFETY: an output this frame owns, and a destructor for the records this module makes.
        unsafe { pthread_key_create(&mut key, Some(finished)) };
        key
    });
    let Some(stack) = take_stack(bytes) else {
        unsafe { pthread_attr_destroy(&mut copy) };
        return libc::EAGAIN;
    };
    unsafe {
        pthread_attr_setstack(&mut copy, stack.top(), stack.bytes);
        pthread_attr_setguardsize(&mut copy, PAGE);
    }
    let record = Box::into_raw(Box::new(Record {
        thread: 0,
        stack,
        start,
        argument,
        mxcsr: mxcsr(),
        detached,
        finished: false,
    }));
    // Listed before the thread can end, so its finish finds it.
    let mut state = state();
    let mut created: libc::pthread_t = 0;
    let result = unsafe { __real_pthread_create(&mut created, &copy, thread_start, record.cast()) };
    unsafe { pthread_attr_destroy(&mut copy) };
    if result != 0 {
        drop(state);
        // SAFETY: the record no thread received.
        give_stack(unsafe { Box::from_raw(record) }.stack);
        return result;
    }
    // SAFETY: the record this call made; the new thread reads only its start fields.
    unsafe { (*record).thread = created };
    state.records.push(record);
    if detached {
        ensure_reaper(&mut state);
    }
    drop(state);
    if !thread.is_null() {
        unsafe { *thread = created };
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_pthread_join(thread: libc::pthread_t, value: *mut *mut c_void) -> c_int {
    let result = unsafe { __real_pthread_join(thread, value) };
    if result != 0 {
        return result;
    }
    let mut state = state();
    // SAFETY: listed records, alive until unlisted.
    if let Some(index) = state.records.iter().position(|&record| unsafe { pthread_equal((*record).thread, thread) } != 0) {
        let record = state.records.swap_remove(index);
        drop(state);
        // SAFETY: the joined thread's record, which nothing reaches any more.
        give_stack(unsafe { Box::from_raw(record) }.stack);
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_pthread_detach(thread: libc::pthread_t) -> c_int {
    let mut state = state();
    // SAFETY: listed records, alive until unlisted.
    let Some(&record) = state.records.iter().find(|&&record| unsafe { pthread_equal((*record).thread, thread) } != 0) else {
        drop(state);
        return unsafe { __real_pthread_detach(thread) };
    };
    // SAFETY: as above.
    unsafe {
        (*record).detached = true;
        if (*record).finished {
            REAP.notify_one();
        }
    }
    ensure_reaper(&mut state);
    0
}

/// `pthread_attr_getguardsize`, which a title's libkernel answers with 0 for every thread on a
/// stack its creator placed (these, whose guard page is there all the same): one page is
/// answered then. std reads it as each thread starts (`pthread_attr_get_np`), refusing a thread
/// without a guard ("there is no guard page"), and takes the page below the stack for its guard,
/// which is these threads' own.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap_pthread_attr_getguardsize(attributes: *const Attributes, size: *mut usize) -> c_int {
    let result = unsafe { __real_pthread_attr_getguardsize(attributes, size) };
    if result == 0 && !size.is_null() && unsafe { *size } == 0 {
        unsafe { *size = PAGE };
    }
    result
}
