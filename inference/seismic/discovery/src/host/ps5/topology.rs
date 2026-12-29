//! The PS5's processors, thread placement, device memory node and
//! firmware identity.

use super::super::resolve;
use super::Sys;
use seismic_topology::{Firmware, HostNode, PciLocation, Processors};

/// The CPUs this process may run on (`cpuset_getaffinity`, else the
/// quota's first CPUs), each its own core of the one memory node
/// ([`Processors::flat`]): FreeBSD names a CPU's SMT sibling only in its
/// scheduler's topology text, which no reading here parses.
pub(crate) fn processors(sys: &impl Sys) -> Processors {
    let allowed = resolve(&[((), &|| sys.affinity().filter(|cpus| !cpus.is_empty()))], (), || {
        (0..sys.parallelism().get()).collect()
    })
    .0;
    Processors::flat(allowed, sys.parallelism())
}

/// The PS5's scheduler places a payload's threads within the CPUs the
/// system gave it, so nothing is placed.
pub(crate) fn place_process(_cpus: &[usize]) -> Result<(), String> {
    Ok(())
}

/// The PS5's scheduler places a payload's threads within the CPUs the
/// system gave it, so nothing is placed.
pub(crate) fn pin(_cpus: &[usize]) -> Result<(), String> {
    Ok(())
}

/// The PS5 has one memory node.
pub(crate) fn device_node(_sys: &impl Sys, _location: PciLocation) -> HostNode {
    HostNode::Any
}

/// The machine's names (`seismic_topology::SystemIdentity`): the PS5 is
/// Sony's, and reports no model, family or enclosure to a payload.
pub(crate) fn firmware(_sys: &impl Sys) -> Firmware {
    Firmware {
        manufacturer: b"Sony Interactive Entertainment".to_vec(),
        name: b"PlayStation 5".to_vec(),
        ..Firmware::default()
    }
}
