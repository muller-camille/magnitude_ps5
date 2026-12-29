//! Step T0 of the server's title port (`inference/ps5/README.md`, "M3, the server as a title"):
//! Rust's std as a PS5 title. Each check says on the kernel log (klogsrv) what std does in a
//! title, `ok <check>: <facts>` or `no <check>: <error>`, then `done`.

#[cfg(all(target_vendor = "sie", ps5_title))]
use ps5_title_rt as _;
#[cfg(all(target_vendor = "sie", not(ps5_title)))]
use ps5_std_rt as _;

use std::ffi::{c_char, c_int, CString};
use std::fmt::Display;
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

extern "C" {
    fn sceKernelDebugOutText(channel: c_int, text: *const c_char) -> c_int;
    fn sceKernelUsleep(microseconds: u32) -> c_int;
    fn sceSystemServiceHideSplashScreen() -> c_int;
}

/// `line` on the kernel log.
fn say(line: &str) {
    if let Ok(text) = CString::new(format!("[magnitude-t0] {line}\n")) {
        // SAFETY: a NUL-terminated line.
        unsafe { sceKernelDebugOutText(0, text.as_ptr()) };
    }
}

fn report<T: Display, E: Display>(check: &str, outcome: Result<T, E>) {
    match outcome {
        Ok(facts) => say(&format!("ok {check}: {facts}")),
        Err(error) => say(&format!("no {check}: {error}")),
    }
}

fn main() {
    say("started");
    report("stderr", writeln!(std::io::stderr(), "[magnitude-t0] std's standard error").map(|()| "written"));
    report("thread", std::thread::spawn(|| 40 + 2).join().map_err(|_| "the thread panicked"));
    report("clock", SystemTime::now().duration_since(UNIX_EPOCH).map(|since| format!("{} s since 1970", since.as_secs())));
    report(
        "write",
        std::fs::create_dir_all("/data/Magnitude/logs")
            .and_then(|()| std::fs::write("/data/Magnitude/logs/t0.txt", b"written by a Rust title\n"))
            .map(|()| "/data/Magnitude/logs/t0.txt"),
    );
    report("read", std::fs::read_to_string("/data/Magnitude/logs/t0.txt").map(|text| text.len()));
    report(
        "list",
        std::fs::read_dir("/data/Magnitude").map(|entries| {
            let names: Vec<String> = entries.filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
            names.join(" ")
        }),
    );
    report("metadata", std::fs::metadata("/data/Magnitude/bin/magnitude-inference.elf").map(|metadata| metadata.len()));
    report("listen", std::net::TcpListener::bind("0.0.0.0:8081").and_then(|listener| listener.local_addr()));
    // title-rt's descriptor paths: std walks a tree with openat, fstatat and unlinkat.
    report("remove_dir_all", remove_tree());
    report("at calls", Ok::<_, String>(at_calls()));
    report("file locks", file_locks());
    report("threads of 9 MiB", big_threads(1));
    report("16 threads of 9 MiB", big_threads(16));
    report("thread of 256 KiB", std::thread::Builder::new().stack_size(256 << 10).spawn(|| 7).map(|handle| handle.join().map_or(0, |value| value)));
    report("64 detached threads", detached_threads());
    report("tokio spawn_blocking, 9 MiB stacks", blocking_pool());
    report("set_modified", set_modified());
    // Randomness: std's hash keys (the platform's arc4random_buf), and title-rt's getrandom
    // (kern.arandom), which TLS keys come from.
    report("hash keys", std::panic::catch_unwind(|| format!("{:?}", std::collections::hash_map::RandomState::new())).map_err(|_| "panicked"));
    #[cfg(all(target_vendor = "sie", ps5_title))]
    report("getrandom", random_bytes());
    // title-rt's getaddrinfo: a literal, localhost, and a name for the console's resolver.
    for address in ["192.167.1.1:80", "localhost:8082", "huggingface.co:443"] {
        report(&format!("resolve {address}"), std::net::ToSocketAddrs::to_socket_addrs(address).map(|found| format!("{:?}", found.collect::<Vec<_>>())));
    }
    // T1: what mio does as tokio's runtime starts, one call at a time.
    primitives();
    // T1: tokio on several worker threads, its sockets non-blocking through mio and kqueue.
    report("tokio", serve(std::time::Duration::from_secs(SERVE_SECONDS)));
    say("done");
}

/// A small tree made under `/data/Magnitude/logs` and removed, step by step where a step fails:
/// a file, an empty folder, then the rest with `remove_dir_all`.
fn remove_tree() -> std::io::Result<String> {
    let root = std::path::Path::new("/data/Magnitude/logs/t0-tree");
    std::fs::create_dir_all(root.join("a/b"))?;
    std::fs::create_dir_all(root.join("empty"))?;
    std::fs::write(root.join("a/one.txt"), b"1")?;
    std::fs::write(root.join("a/b/two.txt"), b"2")?;
    std::fs::write(root.join("loose.txt"), b"3")?;
    let step = |name: &str, outcome: std::io::Result<()>| match outcome {
        Ok(()) => format!("{name} ok"),
        Err(error) => format!("{name} failed ({error})"),
    };
    let steps = [
        step("remove_file", std::fs::remove_file(root.join("loose.txt"))),
        step("remove_dir", std::fs::remove_dir(root.join("empty"))),
        step("remove_dir_all", std::fs::remove_dir_all(root)),
    ];
    let outcome = steps.join(", ");
    if root.exists() {
        return Err(std::io::Error::other(format!("{outcome}; the tree is still there")));
    }
    Ok(outcome)
}

/// The stack every thread of the service takes (`seismic_threads::STACK_BYTES`).
const SERVICE_STACK: usize = 9 << 20;

/// The title's free flexible memory, in MiB: where libkernel takes thread stacks from.
fn flexible_mib() -> usize {
    extern "C" {
        fn sceKernelAvailableFlexibleMemorySize(size: *mut usize) -> c_int;
    }
    let mut size = 0usize;
    // SAFETY: an output this frame owns.
    unsafe { sceKernelAvailableFlexibleMemorySize(&mut size) };
    size >> 20
}

/// Threads that end on their own, detached, then the flexible memory once they have.
fn detached_threads() -> std::io::Result<String> {
    let before = flexible_mib();
    for _ in 0..64 {
        drop(std::thread::Builder::new().stack_size(SERVICE_STACK).spawn(|| std::thread::sleep(std::time::Duration::from_millis(50)))?);
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    Ok(format!("ended; flexible memory {before} MiB free before, {} MiB after", flexible_mib()))
}

/// `count` threads with the service's stack, held at once, then joined.
fn big_threads(count: usize) -> std::io::Result<String> {
    let before = flexible_mib();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(count + 1));
    let mut handles = Vec::new();
    for index in 0..count {
        let barrier = barrier.clone();
        match std::thread::Builder::new().stack_size(SERVICE_STACK).spawn(move || {
            barrier.wait();
            index
        }) {
            Ok(handle) => handles.push(handle),
            Err(error) => return Err(std::io::Error::other(format!("thread {index} of {count}: {error} ({:?})", error.raw_os_error()))),
        }
    }
    let during = flexible_mib();
    barrier.wait();
    let joined = handles.into_iter().filter_map(|handle| handle.join().ok()).count();
    Ok(format!("{joined} started and joined; flexible memory {before} MiB free before, {during} MiB while they ran"))
}

/// A tokio runtime built as the service builds its own, running one `spawn_blocking` task, given
/// five seconds.
fn blocking_pool() -> std::io::Result<String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().thread_stack_size(SERVICE_STACK).build()?;
    runtime.block_on(async {
        match tokio::time::timeout(std::time::Duration::from_secs(5), tokio::task::spawn_blocking(|| 42)).await {
            Ok(Ok(value)) => Ok(format!("answered {value}")),
            Ok(Err(error)) => Err(std::io::Error::other(error.to_string())),
            Err(_) => Err(std::io::Error::other("no answer within 5 s")),
        }
    })
}

/// std's file locks (`flock`), as the model store takes them: a try, an unlock, and a blocking
/// lock given five seconds on a thread of its own.
fn file_locks() -> std::io::Result<String> {
    let path = "/data/Magnitude/logs/t0-lock";
    let file = std::fs::File::options().create(true).truncate(false).write(true).open(path)?;
    let tried = format!("{:?}", file.try_lock());
    file.unlock()?;
    let shared = format!("{:?}", file.try_lock_shared());
    file.unlock()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let outcome = file.lock().map(|()| "taken").map_err(|error| error.to_string());
        let _ = sender.send(outcome);
        let _ = file.unlock();
    });
    let blocking = match receiver.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(outcome) => format!("{outcome:?}"),
        Err(_) => "still waiting after 5 s".to_owned(),
    };
    Ok(format!("try_lock {tried}, try_lock_shared {shared}, lock {blocking}"))
}

/// The calls std's `remove_dir_all` walks a tree with, each on its own, with what it answers.
fn at_calls() -> String {
    let _ = std::fs::create_dir_all("/data/Magnitude/logs/t0-at/sub");
    let _ = std::fs::write("/data/Magnitude/logs/t0-at/file.txt", b"x");
    let root = c"/data/Magnitude/logs/t0-at";
    let outcome = |result: std::ffi::c_int| if result >= 0 { "ok".to_string() } else { std::io::Error::last_os_error().to_string() };
    let mut steps = Vec::new();
    // SAFETY: NUL-terminated paths; descriptors this function opens and closes.
    unsafe {
        for (name, flags) in [
            ("openat dir+nofollow", libc::O_CLOEXEC | libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_DIRECTORY),
            ("openat dir", libc::O_CLOEXEC | libc::O_RDONLY | libc::O_DIRECTORY),
            ("openat nofollow", libc::O_CLOEXEC | libc::O_RDONLY | libc::O_NOFOLLOW),
        ] {
            let fd = libc::openat(libc::AT_FDCWD, root.as_ptr(), flags);
            steps.push(format!("{name} {}", outcome(fd)));
            if fd >= 0 {
                libc::close(fd);
            }
        }
        let fd = libc::openat(libc::AT_FDCWD, root.as_ptr(), libc::O_CLOEXEC | libc::O_RDONLY | libc::O_DIRECTORY);
        if fd >= 0 {
            let mut status: libc::stat = std::mem::zeroed();
            steps.push(format!("fstatat {}", outcome(libc::fstatat(fd, c"file.txt".as_ptr(), &mut status, libc::AT_SYMLINK_NOFOLLOW))));
            steps.push(format!("unlinkat file {}", outcome(libc::unlinkat(fd, c"file.txt".as_ptr(), 0))));
            steps.push(format!("unlinkat dir {}", outcome(libc::unlinkat(fd, c"sub".as_ptr(), libc::AT_REMOVEDIR))));
            let directory = libc::fdopendir(fd);
            steps.push(format!("fdopendir {}", if directory.is_null() { std::io::Error::last_os_error().to_string() } else { "ok".into() }));
            if directory.is_null() {
                libc::close(fd);
            } else {
                libc::closedir(directory);
            }
        }
        steps.push(format!("unlinkat root {}", outcome(libc::unlinkat(libc::AT_FDCWD, root.as_ptr(), libc::AT_REMOVEDIR))));
    }
    steps.join(", ")
}

/// A file's modification time set through its descriptor (`futimens`) and read back.
fn set_modified() -> std::io::Result<String> {
    let path = "/data/Magnitude/logs/t0.txt";
    let when = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    std::fs::File::options().write(true).open(path)?.set_modified(when)?;
    let read = std::fs::metadata(path)?.modified()?;
    Ok(format!("set 1700000000, read {}", read.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())))
}

/// 32 bytes from getrandom(2), as the getrandom crate asks for them.
#[cfg(all(target_vendor = "sie", ps5_title))]
fn random_bytes() -> std::io::Result<String> {
    extern "C" {
        fn getrandom(buffer: *mut u8, length: usize, flags: u32) -> isize;
    }
    let mut bytes = [0u8; 32];
    // SAFETY: a buffer of the length given.
    match unsafe { getrandom(bytes.as_mut_ptr(), bytes.len(), 0) } {
        32 => Ok(bytes.iter().take(8).map(|byte| format!("{byte:02x}")).collect::<String>() + "..."),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// The calls mio makes as a tokio runtime starts (`Poll::new`, its pipe waker), each reported.
fn primitives() {
    fn outcome(result: libc::c_int) -> Result<libc::c_int, std::io::Error> {
        if result < 0 { Err(std::io::Error::last_os_error()) } else { Ok(result) }
    }
    // SAFETY: plain calls on descriptors made here.
    unsafe {
        let queue = outcome(libc::kqueue());
        report("kqueue", queue.as_ref().map(|fd| *fd).map_err(|error| error.to_string()));
        report("kqueue F_SETFD", outcome(libc::fcntl(*queue.as_ref().unwrap_or(&-1), libc::F_SETFD, libc::FD_CLOEXEC)));
        let mut fds = [-1; 2];
        report("pipe", outcome(libc::pipe(fds.as_mut_ptr())).map(|_| format!("{fds:?}")));
        report("pipe2", outcome(libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC)).map(|_| format!("{fds:?}")));
        let flags = libc::fcntl(fds[0], libc::F_GETFL);
        report("pipe F_GETFL", outcome(flags));
        report("pipe F_SETFL", outcome(libc::fcntl(fds[0], libc::F_SETFL, flags | libc::O_NONBLOCK)));
        if let Ok(queue) = queue {
            let mut change: libc::kevent = std::mem::zeroed();
            change.ident = fds[0] as usize;
            change.filter = libc::EVFILT_READ;
            change.flags = libc::EV_ADD | libc::EV_CLEAR | libc::EV_RECEIPT;
            let mut received: libc::kevent = std::mem::zeroed();
            let count = libc::kevent(queue, &change, 1, &mut received, 1, std::ptr::null());
            report(
                "kevent register",
                outcome(count).map(|count| format!("{count} event, flags {:#x}, data {}", received.flags, received.data)),
            );
        }
    }
    let poll = mio::Poll::new();
    report("mio Poll", poll.as_ref().map(|_| "made").map_err(|error| error.to_string()));
    if let Ok(poll) = &poll {
        report("mio Waker", mio::Waker::new(poll.registry(), mio::Token(0)).map(|_| "made"));
    }
    report("tokio current_thread io", tokio::runtime::Builder::new_current_thread().enable_io().build().map(|_| "built"));
    report("tokio current_thread time", tokio::runtime::Builder::new_current_thread().enable_time().build().map(|_| "built"));
    report("tokio multi_thread bare", tokio::runtime::Builder::new_multi_thread().worker_threads(2).build().map(|_| "built"));
}

/// How long the tokio server answers on port 8082.
const SERVE_SECONDS: u64 = 120;

/// An HTTP server on port 8082 for `duration`, on a multi-threaded tokio runtime: each request is
/// answered with its number and the worker thread's name. Its count of answers, or the error.
fn serve(duration: std::time::Duration) -> std::io::Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .thread_name("t1-worker")
        .build()
        .map_err(|error| std::io::Error::new(error.kind(), format!("building the runtime: {error}")))?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind("0.0.0.0:8082")
            .await
            .map_err(|error| std::io::Error::new(error.kind(), format!("binding: {error}")))?;
        say(&format!("serving on {} for {} s", listener.local_addr()?, duration.as_secs()));
        let answered = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let deadline = tokio::time::Instant::now() + duration;
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                () = tokio::time::sleep_until(deadline) => break,
            };
            let (mut stream, peer) = accepted.map_err(|error| std::io::Error::new(error.kind(), format!("accepting: {error}")))?;
            let answered = std::sync::Arc::clone(&answered);
            tokio::spawn(async move {
                let mut request = [0u8; 2048];
                let mut read = 0;
                while read < request.len() {
                    match stream.read(&mut request[read..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(count) => read += count,
                    }
                    if request[..read].windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let number = answered.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                let thread = std::thread::current().name().unwrap_or("?").to_owned();
                let body = format!("hello from a PS5 title: answer {number} to {peer}, on {thread}\n");
                let response = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
        Ok(format!("{} answers", answered.load(std::sync::atomic::Ordering::Relaxed)))
    })
}

/// Called by the title's start code when main returns (PS5_Vulkan's `app_crt.cpp`). A title may
/// not make the exit system call, so it stays open, idle, until it is closed from the PS menu.
#[unsafe(no_mangle)]
pub extern "C" fn catchReturnFromMain(_status: c_int) -> ! {
    // SAFETY: no arguments.
    unsafe { sceSystemServiceHideSplashScreen() };
    loop {
        // SAFETY: no pointers.
        unsafe { sceKernelUsleep(60_000_000) };
    }
}
