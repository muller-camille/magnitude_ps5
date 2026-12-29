//! Host RAM sample on the PS5: the memory the process allocates from, a
//! payload's flexible memory or a title's direct memory.

use super::super::{apply_host_user_limit, beyond, ColdPages, Counted, HostSample, Lag, Supply};
use super::Sys;
use seismic_topology::StoreMemoryLimit;
use std::time::{Duration, Instant};

/// Host RAM now: the memory this process allocates from
/// ([`super::capacity`]), and what of it is free as its supply. The console
/// gives a process no machine-wide figure, nor a pressure level, swap,
/// compression or refaults: none of those is counted.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn sample(sys: &impl Sys) -> HostSample {
    sample_with_limits(sys, &StoreMemoryLimit::default())
}

/// [`sample`] with the configured host memory limits applied ([`apply_host_user_limit`]). The
/// console keeps no free-page target for a process, so no floor is applied below them.
pub(crate) fn sample_with_limits(sys: &impl Sys, limit: &StoreMemoryLimit) -> HostSample {
    let at = Instant::now();
    let memory = sys.memory();
    let counted_at = Instant::now();
    let applied_floor = 0;
    let (total, supply, user_reserve, user_cap) = apply_host_user_limit(
        memory.configured,
        Supply {
            free_beyond_target: beyond(memory.available, 0),
            clean_cache: 0,
            cold_reclaimable: 0,
        },
        applied_floor,
        limit,
    );
    HostSample {
        at,
        page_bytes: sys.page(),
        total,
        supply,
        reclaim_band: 0,
        counted: Counted {
            at: counted_at,
            lag: counted_at.duration_since(at),
        },
        cold: ColdPages::default(),
        // No swap or compression on the console.
        evicted_anon: 0,
        swap_used: 0,
        own_reclaimed: None,
        wired: None,
        harm: None,
        pressure: None,
        psi_stall_us: None,
        // The budget is charged and credited in the call that maps or
        // unmaps.
        lag: Lag {
            release: Duration::ZERO,
            growth: Duration::ZERO,
        },
        applied_floor,
        user_reserve,
        user_cap,
        commit_headroom: None,
    }
}
