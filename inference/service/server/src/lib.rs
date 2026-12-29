//! The inference service's composition-root library: model assessment (the environment and its
//! identity, the measurement job and the automatic assessment pool), model residency on the
//! engine worker and its exclusion with the measurement job, the model store with the devices
//! it serves, the shared resolved-configuration cache, the hardware endpoint's provider and
//! contained child processes.

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "tests start threads of their own; the code they test starts its threads through seismic-threads"))]

/// A startup step on standard error, on the console only, where nothing else marks a start's
/// progress: a PS5 title's standard error reaches the kernel log (`inference/ps5/title-rt`),
/// so the last step written names where a start stalls.
macro_rules! console_step {
    ($($argument:tt)*) => {
        #[cfg(target_vendor = "sie")]
        eprintln!(
            "magnitude-inference: startup at {:.1} s: {}",
            $crate::console_started().elapsed().as_secs_f64(),
            format_args!($($argument)*)
        );
    };
}

/// When the first console step was marked: the clock [`console_step`]'s seconds count from.
#[cfg(target_vendor = "sie")]
#[doc(hidden)]
pub fn console_started() -> std::time::Instant {
    static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *STARTED.get_or_init(std::time::Instant::now)
}

pub mod allocator;
pub mod assessment;
pub mod build_identity;
pub mod cli;
pub mod configurations;
pub mod device_lock;
pub mod hardware;
pub mod machine_budget;
pub mod memory_domains;
pub mod model_store;
pub mod priority;
pub mod residency;
pub mod serving;
pub mod store_runtime;
pub mod worker_process;

/// Makes the token ACN configures at runtime the only Hugging Face credential ICN presents: the
/// Hub client must never resolve one from the environment (`HF_TOKEN`, `HUGGING_FACE_HUB_TOKEN`,
/// `HF_TOKEN_PATH`) or the Hugging Face token file, and engine workers inherit none.
///
/// # Safety
///
/// Changes the process environment, so it must run before any other thread starts.
pub unsafe fn isolate_hub_credentials() {
    // SAFETY: the caller guarantees no other thread reads or writes the environment.
    unsafe {
        std::env::set_var("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1");
        for name in ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN", "HF_TOKEN_PATH"] {
            std::env::remove_var(name);
        }
    }
}
