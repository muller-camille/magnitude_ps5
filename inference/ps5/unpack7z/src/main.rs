//! Extracts a 7z archive on a PS5 (`inference/ps5/README.md`, "Unpack a 7z archive"):
//!
//! ```text
//! unpack7z <archive.7z> [destination] [-p <password>]
//! ```
//!
//! A payload, started from a console shell that passes arguments (shsrv): elfldr passes none, and
//! then it prints its usage. The destination defaults to a directory beside the archive, named
//! after it. Files there are overwritten. Each file's checksum is verified as it is written, and
//! an entry whose name leads out of the destination is refused.

#[cfg(target_vendor = "sie")]
use ps5_std_rt as _;

use sevenz_rust2::{ArchiveReader, Error, Password};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage: unpack7z <archive.7z> [destination] [-p <password>]";

/// The decoder threads for LZMA2 streams written by several: a payload gets 5 of the console's
/// 16 CPUs, which `available_parallelism` does not see.
const THREADS: u32 = 4;

/// What to extract, where, with which password.
struct Request {
    archive: PathBuf,
    destination: PathBuf,
    password: Password,
}

impl Request {
    /// The request the arguments make, or why they make none.
    fn parse(arguments: &[String]) -> Result<Self, String> {
        let mut paths = Vec::new();
        let mut password = Password::empty();
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "-h" | "--help" => return Err(String::new()),
                "-p" | "--password" => {
                    let value = arguments.next().ok_or("-p needs a password")?;
                    password = Password::new(value);
                }
                path => paths.push(PathBuf::from(path)),
            }
        }
        let mut paths = paths.into_iter();
        let archive = paths.next().ok_or("no archive given")?;
        let destination = paths.next().unwrap_or_else(|| beside(&archive));
        if paths.next().is_some() {
            return Err("more than an archive and a destination given".into());
        }
        Ok(Self { archive, destination, password })
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let request = match Request::parse(&arguments) {
        Ok(request) => request,
        Err(reason) if reason.is_empty() => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(reason) => {
            eprintln!("unpack7z: {reason}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match unpack(&request) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("unpack7z: {reason}");
            ExitCode::FAILURE
        }
    }
}

/// Extracts `request.archive` into `request.destination`, one line per file, then a summary.
fn unpack(request: &Request) -> Result<(), String> {
    let started = Instant::now();
    let archive = request.archive.display();
    let mut reader = ArchiveReader::open(&request.archive, request.password.clone()).map_err(|error| format!("{archive}: {}", describe(&error)))?;
    reader.set_thread_count(THREADS);
    let entries = reader.archive().files.len();
    let size: u64 = reader.archive().files.iter().map(|entry| entry.size()).sum();
    let destination = &request.destination;
    println!("{archive}: {entries} entries, {} to {}", bytes(size), destination.display());
    fs::create_dir_all(destination).map_err(|error| format!("{}: {error}", destination.display()))?;

    let mut files = 0u64;
    let mut written = 0u64;
    reader
        .for_each_entries(|entry, data| {
            if entry.is_anti_item() {
                return Ok(true);
            }
            let relative = inside(entry.name())
                .ok_or_else(|| Error::Other(format!("{:?} names no path inside the destination; refused", entry.name()).into()))?;
            let path = destination.join(&relative);
            if entry.is_directory() {
                fs::create_dir_all(&path).map_err(|error| failed(&path, error))?;
                return Ok(true);
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| failed(parent, error))?;
            }
            let mut file = BufWriter::with_capacity(1 << 20, File::create(&path).map_err(|error| failed(&path, error))?);
            // A read error is the archive's (a bad checksum among them): it keeps its own text.
            let copied = io::copy(data, &mut file)?;
            file.flush().map_err(|error| failed(&path, error))?;
            files += 1;
            written += copied;
            println!("{:>10} {}", bytes(copied), relative.display());
            Ok(true)
        })
        .map_err(|error| format!("{archive}: {}", describe(&error)))?;

    let seconds = started.elapsed().as_secs_f64();
    let rate = if seconds > 0.0 { written as f64 / seconds } else { 0.0 };
    println!("done: {files} files, {} in {seconds:.1} s ({}/s)", bytes(written), bytes(rate as u64));
    Ok(())
}

/// The default destination: `archive` without its extension, or with `.d` added if it has none.
fn beside(archive: &Path) -> PathBuf {
    match archive.extension() {
        Some(_) => archive.with_extension(""),
        None => archive.with_extension("d"),
    }
}

/// An entry's name as a relative path, or none when it is empty or climbs out (`..`). 7-Zip
/// writes either separator, and leading ones are dropped, so the path is always relative.
fn inside(name: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            part => path.push(part),
        }
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

/// An archive error for a person: the decoder's own text is its variant's debug form.
fn describe(error: &Error) -> String {
    match error {
        Error::PasswordRequired => "encrypted: give its password with -p".into(),
        Error::MaybeBadPassword(_) => "wrong password, or a damaged archive".into(),
        Error::ChecksumVerificationFailed | Error::NextHeaderCrcMismatch => "a checksum does not match: the archive is damaged".into(),
        Error::BadSignature(_) => "not a 7z archive".into(),
        Error::Io(error, _) | Error::FileOpen(error, _) => error.to_string(),
        Error::Other(text) | Error::Unsupported(text) => text.to_string(),
        Error::UnsupportedCompressionMethod(method) => format!("compressed with {method}, which this build does not decode"),
        error => error.to_string(),
    }
}

/// A file error as the archive's error, naming the file.
fn failed(path: &Path, error: io::Error) -> Error {
    Error::Other(format!("{}: {error}", path.display()).into())
}

/// `count` bytes for a person: B, KiB, MiB or GiB.
fn bytes(count: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = count as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{count} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::{beside, inside};
    use std::path::{Path, PathBuf};

    #[test]
    fn names_stay_inside() {
        assert_eq!(inside("a/b.txt"), Some(PathBuf::from("a").join("b.txt")));
        assert_eq!(inside("a\\b.txt"), Some(PathBuf::from("a").join("b.txt")));
        assert_eq!(inside("/etc/passwd"), Some(PathBuf::from("etc").join("passwd")));
        assert_eq!(inside("./a"), Some(PathBuf::from("a")));
        assert_eq!(inside("a/../../b"), None);
        assert_eq!(inside(".."), None);
        assert_eq!(inside(""), None);
    }

    #[test]
    fn the_destination_is_beside_the_archive() {
        assert_eq!(beside(Path::new("/data/games.7z")), PathBuf::from("/data/games"));
        assert_eq!(beside(Path::new("/data/games")), PathBuf::from("/data/games.d"));
    }
}
