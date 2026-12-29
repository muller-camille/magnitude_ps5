//! Magnitude's PS5 console probe (`inference/ps5/README.md`, milestone M1).
//!
//! Sent to elfldr, whose connection is this payload's stdout: each check prints
//! one line, `ok <check>: <facts>` or `no <check>: <error>`, so a run reads as a
//! report in the terminal that sent it. A check that may crash the payload says
//! so first (`.. <check>: ...`): output that stops after it names the crash.

use ps5_std_rt as _;

use std::ffi::CString;
use std::fmt::Display;
use std::io::Write;

mod jit;
mod sources;

fn report<T: Display, E: Display>(check: &str, outcome: Result<T, E>) {
    match outcome {
        Ok(facts) => say(&format!("ok {check}: {facts}")),
        Err(error) => say(&format!("no {check}: {error}")),
    }
}

/// One line to the sender, flushed at once so it arrives before a crash.
/// The sender may already be gone: a write to its closed socket is ignored.
fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn main() {
    say(&format!("magnitude-ps5-probe {}", env!("CARGO_PKG_VERSION")));
    report("cpus", cpus());
    report("threads", threads());
    report("physical_memory", sysctl_u64("hw.physmem").map(gib));
    report("largest_mapping", largest_mapping().map(gib));
    for volume in ["/data", "/mnt/usb0", "/mnt/usb1", "/mnt/ext0", "/mnt/ext1"] {
        if std::path::Path::new(volume).exists() {
            report(&format!("volume {volume}"), volume_space(volume));
        }
    }
    report("pread /data", pread_round_trip("/data/magnitude-probe.bin"));
    report("tcp_listener", tcp_listener());
    report("socket_pair", socket_pair());
    report("current_exe", std::env::current_exe().map(|path| path.display().to_string()));
    report("home", std::env::var("HOME").map_err(|error| format!("HOME: {error}")));
    sources::report_all();
    // Last: these may crash the payload.
    report("code_pages", jit::code_pages());
    report("cranelift", jit::cranelift());
    say("done");
}

fn cpus() -> Result<String, String> {
    let usable = std::thread::available_parallelism().map_err(|error| error.to_string())?;
    let online = sysctl_u64("hw.ncpu")?;
    Ok(format!("{usable} usable of {online}"))
}

fn threads() -> Result<String, String> {
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4u64)
            .map(|part| scope.spawn(move || (part * 1_000_000..(part + 1) * 1_000_000).sum::<u64>()))
            .collect();
        let total: u64 = workers.into_iter().map(|worker| worker.join().unwrap_or(0)).sum();
        if total == 7_999_998_000_000 {
            Ok(format!("4 threads summed {total}"))
        } else {
            Err(format!("4 threads summed {total}, expected 7999998000000"))
        }
    })
}

fn gib(bytes: u64) -> String {
    format!("{:.2} GiB", bytes as f64 / (1u64 << 30) as f64)
}

fn sysctl_u64(name: &str) -> Result<u64, String> {
    let key = CString::new(name).map_err(|error| error.to_string())?;
    let mut value = [0u8; 8];
    let mut length = value.len();
    // SAFETY: `value` holds `length` writable bytes; the name is NUL-terminated.
    let status = unsafe {
        libc::sysctlbyname(key.as_ptr(), value.as_mut_ptr().cast(), &mut length, std::ptr::null(), 0)
    };
    if status != 0 {
        return Err(format!("sysctl {name}: {}", std::io::Error::last_os_error()));
    }
    match length {
        4 => Ok(u64::from(u32::from_ne_bytes([value[0], value[1], value[2], value[3]]))),
        8 => Ok(u64::from_ne_bytes(value)),
        other => Err(format!("sysctl {name}: {other} bytes")),
    }
}

/// The largest anonymous mapping the kernel grants, halving from 16 GiB to
/// 1/8 GiB. Never written, so it holds no memory; unmapped at once.
fn largest_mapping() -> Result<u64, String> {
    let mut bytes = 16u64 << 30;
    while bytes >= 1 << 27 {
        // SAFETY: a fresh anonymous private mapping, unmapped below.
        let base = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                bytes as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_ANON | libc::MAP_PRIVATE,
                -1,
                0,
            )
        };
        if base != libc::MAP_FAILED {
            // SAFETY: the mapping made above, whole.
            unsafe { libc::munmap(base, bytes as usize) };
            return Ok(bytes);
        }
        bytes /= 2;
    }
    Err(format!("no mapping of 128 MiB: {}", std::io::Error::last_os_error()))
}

fn volume_space(path: &str) -> Result<String, String> {
    let at = CString::new(path).map_err(|error| error.to_string())?;
    // SAFETY: `statvfs` is plain data the call fills.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path and a writable `statvfs`.
    if unsafe { libc::statvfs(at.as_ptr(), &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let unit = stat.f_frsize as u64;
    Ok(format!(
        "{} free of {}",
        gib(stat.f_bavail as u64 * unit),
        gib(stat.f_blocks as u64 * unit)
    ))
}

/// Writes 8 MiB, reads it back with positioned reads (the engine's read
/// path off Linux), compares, and removes the file.
fn pread_round_trip(path: &str) -> Result<String, String> {
    use std::os::unix::fs::FileExt;
    let pattern: Vec<u8> = (0..8u32 << 20).map(|index| (index.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let outcome = (|| -> std::io::Result<String> {
        std::fs::write(path, &pattern)?;
        let file = std::fs::File::open(path)?;
        let mut back = vec![0u8; pattern.len()];
        let started = std::time::Instant::now();
        for (index, chunk) in back.chunks_mut(1 << 20).enumerate() {
            file.read_exact_at(chunk, (index << 20) as u64)?;
        }
        let elapsed = started.elapsed();
        if back != pattern {
            return Err(std::io::Error::other("the bytes read back differ from those written"));
        }
        Ok(format!("8 MiB written and read back in {elapsed:.2?}"))
    })();
    let _ = std::fs::remove_file(path);
    outcome.map_err(|error| error.to_string())
}

/// A Unix socket pair, the in-process worker's transport: a line across it,
/// then a shutdown of one end, which the other reads as its end.
fn socket_pair() -> Result<String, String> {
    use std::io::{BufRead, Read};
    use std::os::unix::net::UnixStream;
    let (mut host, worker) = UnixStream::pair().map_err(|error| format!("socketpair: {error}"))?;
    writeln!(host, "hello").map_err(|error| error.to_string())?;
    let mut reader = std::io::BufReader::new(worker.try_clone().map_err(|error| error.to_string())?);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|error| error.to_string())?;
    host.shutdown(std::net::Shutdown::Both).map_err(|error| format!("shutdown: {error}"))?;
    let mut rest = Vec::new();
    let read = reader.read_to_end(&mut rest).map_err(|error| error.to_string())?;
    match (line.as_str(), read) {
        ("hello\n", 0) => Ok("a line across, and the end read after a shutdown".into()),
        _ => Err(format!("read {line:?}, then {read} bytes after a shutdown")),
    }
}

fn tcp_listener() -> Result<String, String> {
    let listener = std::net::TcpListener::bind("0.0.0.0:0").map_err(|error| error.to_string())?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    Ok(format!("bound {address}"))
}
