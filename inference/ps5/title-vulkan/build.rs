//! The dispatch's shader as SPIR-V (glslangValidator, which PS5_Vulkan's set-up installs), and,
//! for a title, the link argument that has title/link.sh link RADV.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let source = "shaders/double.comp";
    println!("cargo:rerun-if-changed={source}");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("double.spv");
    let status = Command::new("glslangValidator")
        .args(["-V", "--target-env", "vulkan1.2", "-o"])
        .arg(&out)
        .arg(source)
        .status()
        .unwrap_or_else(|error| panic!("glslangValidator could not run ({error}): install it (glslang-tools)"));
    assert!(status.success(), "glslangValidator failed on {source}");
    if std::env::var("CARGO_CFG_TARGET_VENDOR").as_deref() == Ok("sie") && std::env::var_os("CARGO_CFG_PS5_TITLE").is_some() {
        println!("cargo:rustc-link-arg=--ps5-title-radv");
    }
}
