//! The command line the service parses: the one it was given, or on a PS5 started without any (by
//! the home-screen title or an ELF loader) the console installation's.

use std::ffi::OsString;

/// The command line to parse, the program's name first.
pub(crate) fn arguments() -> Vec<OsString> {
    platform::arguments()
}

/// The arguments in a settings file's `text`: words separated by spaces or lines; a line starting
/// with `#` is a comment.
#[cfg(any(test, target_vendor = "sie"))]
fn words(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .flat_map(str::split_whitespace)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn settings_are_words_across_lines() {
        let text = "# The service\nserve --bind 0.0.0.0:9000\n  --cache-root /data/c\n\n";
        assert_eq!(words(text), ["serve", "--bind", "0.0.0.0:9000", "--cache-root", "/data/c"]);
    }
}

#[cfg(not(target_vendor = "sie"))]
mod platform {
    use std::ffi::OsString;

    pub(super) fn arguments() -> Vec<OsString> {
        std::env::args_os().collect()
    }
}

/// A payload started from the console's menus gets no arguments and no terminal. It serves the
/// installation at [`ROOT`] with the arguments in `serve.args` there, or [`defaults`] without that
/// file, and what it prints goes to `logs/magnitude.log` there (`inference/ps5/README.md`). Started
/// with arguments (from shsrv), it runs them and prints to its terminal.
#[cfg(target_vendor = "sie")]
mod platform {
    use std::ffi::OsString;
    use std::fs::{self, OpenOptions};
    use std::io::{self, Write};
    use std::os::fd::AsRawFd;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// The console installation: `installation.json`, `bin/`, `catalog/`, `models/` and the rest.
    const ROOT: &str = "/data/Magnitude";

    /// The certificate authorities HTTPS trusts: the console has no system store, so the
    /// installation carries one (`inference/ps5/install.sh`).
    const CERTIFICATES: &str = "/data/Magnitude/certs/ca-certificates.crt";

    /// The user cache directory: a payload has no `HOME`, and `/.cache` is read-only.
    const CACHE: &str = "/data/Magnitude/cache";

    pub(super) fn arguments() -> Vec<OsString> {
        installation_environment();
        let mut given = std::env::args_os();
        let program = given.next().unwrap_or_else(|| crate::cli::EXECUTABLE.into());
        // A title starts from the home screen, with no command line: what its start code passes
        // after the program is none of the service's arguments.
        let rest: Vec<OsString> = if cfg!(ps5_title) { Vec::new() } else { given.collect() };
        if !rest.is_empty() {
            return std::iter::once(program).chain(rest).collect();
        }
        let root = Path::new(ROOT);
        log_to(&root.join("logs"));
        let settings = root.join("serve.args");
        let rest = match fs::read_to_string(&settings) {
            Ok(text) => super::words(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => defaults(root),
            Err(error) => {
                eprintln!("magnitude-inference: {}: {error}", settings.display());
                std::process::exit(2);
            }
        };
        eprintln!("magnitude-inference: {}", rest.join(" "));
        std::iter::once(program).chain(rest.into_iter().map(OsString::from)).collect()
    }

    /// What the console's environment lacks, from the installation, where nothing names others:
    /// `SSL_CERT_FILE` naming its [`CERTIFICATES`], which the Hugging Face client's TLS reads as
    /// the system store (without one the model store refuses to open), and `XDG_CACHE_HOME` naming
    /// its [`CACHE`], where Seismic keeps the programs it forms (without it every start compiles
    /// them again). Runs before any thread starts (`cli::main`'s setup).
    fn installation_environment() {
        for (variable, value, present) in [
            ("SSL_CERT_FILE", CERTIFICATES, Path::new(CERTIFICATES).is_file()),
            ("XDG_CACHE_HOME", CACHE, true),
        ] {
            if present && std::env::var_os(variable).is_none() {
                // SAFETY: no other thread has started yet, so nothing reads the environment meanwhile.
                unsafe { std::env::set_var(variable, value) };
            }
        }
    }

    /// `serve` on every interface's port 8080, so a PC on the console's network reaches it, with
    /// the installation's store, cache and, when it has one, local-models configuration.
    fn defaults(root: &Path) -> Vec<String> {
        let path = |name: &str| root.join(name).display().to_string();
        let mut arguments = vec![
            "serve".to_owned(),
            "--bind".to_owned(),
            "0.0.0.0:8080".to_owned(),
            "--installation".to_owned(),
            path("installation.json"),
            "--model-store".to_owned(),
            path("store"),
            "--cache-root".to_owned(),
            path("cache"),
        ];
        if root.join("local-models.json").is_file() {
            arguments.extend(["--local-models-config".to_owned(), path("local-models.json")]);
        }
        arguments
    }

    /// Standard output and error appended to `logs/magnitude.log` in `directory`, which a start is
    /// marked in. Where that fails they stay as they were: there is nowhere else to say so.
    fn log_to(directory: &Path) {
        let opened = fs::create_dir_all(directory)
            .and_then(|()| OpenOptions::new().create(true).append(true).open(directory.join("magnitude.log")));
        let Ok(mut log) = opened else { return };
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let _ = writeln!(log, "--- magnitude-inference {} started at {seconds} (Unix time)", env!("CARGO_PKG_VERSION"));
        for stream in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
            // SAFETY: both descriptors are open files; `dup2` replaces `stream` with the log, which
            // stays open for the process's life (`log` closes only its own descriptor).
            unsafe { libc::dup2(log.as_raw_fd(), stream) };
        }
    }
}
