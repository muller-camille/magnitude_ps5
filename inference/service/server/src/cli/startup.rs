//! Installation startup checks.

use anyhow::Context;
use magnitude_service_models::{ReleaseCatalog, load_release_catalog};

use crate::build_identity;

use super::installation::Installation;

/// Verify that the running executable is the installation's and was built as the engine build the
/// installation declares, then load its release catalog.
pub(crate) fn open_installation_catalog(
    installation: &Installation,
) -> anyhow::Result<ReleaseCatalog> {
    anyhow::ensure!(
        installation.native_build() == build_identity::native_build(),
        "ICN installation native build does not match its executable"
    );
    verify_running_executable(installation)?;
    load_release_catalog(&installation.planner_bundle())
        .context("failed to load the release planner bundle")
}

/// That the running executable is the installation's.
#[cfg(not(target_vendor = "sie"))]
fn verify_running_executable(installation: &Installation) -> anyhow::Result<()> {
    let declared = installation
        .executable()
        .canonicalize()
        .context("failed to resolve the declared ICN executable")?;
    let running = std::env::current_exe()?
        .canonicalize()
        .context("failed to resolve the running ICN executable")?;
    anyhow::ensure!(
        declared == running,
        "running executable is not part of the declared ICN installation"
    );
    Ok(())
}

/// A PS5 payload has no path of its own (`current_exe` fails: a loader maps it from memory), so
/// what binds it to the installation is the engine build, checked before this.
#[cfg(target_vendor = "sie")]
fn verify_running_executable(_: &Installation) -> anyhow::Result<()> {
    Ok(())
}
