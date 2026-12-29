//! The service's link on the console. As a title (`ps5_title`), `title/link.sh` links PS5_Vulkan's
//! recipe, which brings the C++ runtime, and RADV for the Vulkan backend, which this asks for.
//! As a payload, beyond what `ps5-std-rt` gives every PS5 binary:
//!
//! - The C++ runtime as the SDK's `prospero-clang++` links it: cc-rs asks for libc++ alone
//!   (`-lc++`), whose static archive needs libc++abi, and both need LLVM's libunwind, which also
//!   serves std's own unwinding calls (std asks for libgcc_s, which `ps5-std-rt` empties).
//! - libgeom, which sysinfo's FreeBSD disk code (through hf-hub, hf-xet and xet-runtime, which
//!   read only processes and networks) asks the linker for and the SDK does not ship. Nothing in
//!   it is reached, so the linker gets an empty archive by that name, as `ps5-std-rt` gives it for
//!   the libraries std asks for.

use std::{env, fs, path::PathBuf};

fn main() {
    if env::var_os("CARGO_CFG_PS5_TITLE").is_some() {
        println!("cargo:rustc-link-arg=--ps5-title-radv");
        // The RADV archive link.sh takes (title/build.sh's patched one): another links again.
        println!("cargo:rerun-if-env-changed=RADV_ARCHIVE");
        if let Some(archive) = env::var_os("RADV_ARCHIVE") {
            println!("cargo:rerun-if-changed={}", PathBuf::from(archive).display());
        }
    }
    println!("cargo:rustc-link-lib=c++abi");
    println!("cargo:rustc-link-lib=unwind");

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR for a build script"));
    // An archive with no members: just the magic header.
    fs::write(out.join("libgeom.a"), b"!<arch>\n").expect("writing an empty libgeom.a to OUT_DIR");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rerun-if-changed=build.rs");
}
