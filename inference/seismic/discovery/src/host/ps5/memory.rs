//! Host RAM sample on the PS5: the memory the process allocates from, a
//! payload's flexible memory or a title's direct memory.

use super::super::{beyond, ColdPages, Counted, HostSample, Lag, Supply};
use super::Sys;
use std::time::{Duration, Instant};

/// Host RAM now: the memory this process allocates from
/// ([`super::capacity`]), and what of it is free as its supply. The console
/// gives a process no machine-wide figure, nor a pressure level, swap,
/// compression or refaults: none of those is counted.
pub(crate) fn sample(sys: &impl Sys) -> HostSample {
    let at = Instant::now();
    let memory = sys.memory();
    let counted_at = Instant::now();
    HostSample {
        at,
        page_bytes: sys.page(),
        total: memory.configured,
        supply: Supply {
            free_beyond_target: beyond(memory.available, 0),
            clean_cache: 0,
            cold_reclaimable: 0,
        },
        reclaim_band: 0,
        counted: Counted {
            at: counted_at,
            lag: counted_at.duration_since(at),
        },
        cold: ColdPages::default(),
        own_reclaimed: None,
        wired: None,
        harm: None,
        pressure: None,
        // The budget is charged and credited in the call that maps or
        // unmaps.
        lag: Lag {
            release: Duration::ZERO,
            growth: Duration::ZERO,
        },
    }
}
