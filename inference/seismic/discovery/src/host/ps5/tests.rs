use super::super::Supply;
use super::*;
use seismic_topology::Processors;
use std::collections::{BTreeSet, HashMap};

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;
const PAGE: u64 = 16 * 1024;

/// A console's readings, as given.
#[derive(Default)]
struct Console {
    sysctls: HashMap<&'static str, Vec<u8>>,
    memory: Option<ProcessMemory>,
    leaves: HashMap<(u32, u32), [u32; 4]>,
    affinity: Option<BTreeSet<usize>>,
}

impl Console {
    /// A console that configured `configured` bytes of flexible memory for
    /// the process, `available` of them unmapped: a payload.
    fn flexible(configured: u64, available: u64) -> Self {
        Self { memory: Some(ProcessMemory { pool: Pool::Flexible, configured, available }), ..Self::default() }
    }

    /// A console whose direct memory is `configured` bytes, its largest free
    /// run `available`: a title.
    fn direct(configured: u64, available: u64) -> Self {
        Self { memory: Some(ProcessMemory { pool: Pool::Direct, configured, available }), ..Self::default() }
    }

    fn count(mut self, name: &'static str, value: u32) -> Self {
        self.sysctls.insert(name, value.to_ne_bytes().to_vec());
        self
    }

    fn text(mut self, name: &'static str, value: &str) -> Self {
        self.sysctls.insert(name, format!("{value}\0").into_bytes());
        self
    }

    /// The PS5's Zen 2 caches, as AMD's cache topology leaf describes them:
    /// 32 KiB L1 data and instruction and 512 KiB L2 per core of two
    /// threads, 4 MiB L3 per core complex of eight.
    fn zen2(mut self) -> Self {
        let cache = |kind: u32, level: u32, sharing: u32, ways: u32, sets: u32| {
            [kind | level << 5 | 1 << 8 | (sharing - 1) << 14, 63 | (ways - 1) << 22, sets - 1, 0]
        };
        self.leaves.insert((0x8000_0000, 0), [0x8000_0020, 0, 0, 0]);
        self.leaves.insert((0x8000_0001, 0), [0, 0, 1 << 22, 0]);
        for (subleaf, leaf) in [
            cache(1, 1, 2, 8, 64),
            cache(2, 1, 2, 8, 64),
            cache(3, 2, 2, 8, 1024),
            cache(3, 3, 8, 16, 4096),
        ]
        .into_iter()
        .enumerate()
        {
            self.leaves.insert((0x8000_001D, subleaf as u32), leaf);
        }
        self
    }
}

impl Sys for Console {
    fn sysctl(&self, name: &str) -> Option<Vec<u8>> {
        self.sysctls.get(name).cloned()
    }

    fn memory(&self) -> ProcessMemory {
        self.memory.expect("every console gives a process memory: the test gives this one some")
    }

    fn cpuid(&self, leaf: u32, subleaf: u32) -> [u32; 4] {
        self.leaves.get(&(leaf, subleaf)).copied().unwrap_or_default()
    }

    fn affinity(&self) -> Option<BTreeSet<usize>> {
        self.affinity.clone()
    }

    fn page(&self) -> u64 {
        PAGE
    }

    fn parallelism(&self) -> NonZeroUsize {
        NonZeroUsize::new(5).unwrap()
    }
}

/// The machine's RAM is the flexible memory configured for the process,
/// named by its source.
#[test]
fn capacity_is_the_flexible_memory() {
    let console = Console::flexible(8 * GIB, 8 * GIB - 32 * MIB);
    assert_eq!(capacity(&console), Reported::new(8 * GIB, ReportedBy::Ps5FlexibleMemory));
}

/// A title's RAM is the direct memory pool, named by its source.
#[test]
fn capacity_of_a_title_is_its_direct_memory() {
    let console = Console::direct(12 * GIB, 11 * GIB);
    assert_eq!(capacity(&console), Reported::new(12 * GIB, ReportedBy::Ps5DirectMemory));
    assert_eq!(memory::sample(&console).total, 12 * GIB);
}

/// A process with no flexible memory could map nothing: not a console.
#[test]
#[should_panic(expected = "invariant violated")]
fn no_flexible_memory_is_refused() {
    capacity(&Console::flexible(0, 0));
}

/// The firmware release is `kern.sdk_version`'s binary-coded major and
/// minor; the kernel's release where it reports none.
#[test]
fn os_build_reads_the_firmware_release() {
    let version = |value| os_build(&Console::default().count("kern.sdk_version", value));
    assert_eq!(version(0x0403_0000), "PS5 4.03");
    assert_eq!(version(0x1001_0000), "PS5 10.01");
    let release = Console::default().text("kern.osrelease", "11.00-RELEASE");
    assert_eq!(os_build(&release), "PS5 (FreeBSD 11.00-RELEASE)");
    assert_eq!(os_build(&Console::default()), "PS5");
}

/// The last level is the L3 of each core complex, summed over the
/// complexes the kernel's CPUs fill.
#[test]
fn the_last_level_cache_is_every_complexs_l3() {
    let console = Console::default().zen2().count("hw.ncpu", 16);
    assert_eq!(last_level_cache(&console), CacheSize { bytes: 8 * MIB, is_last_level: true });
    let quota = Console::default().zen2();
    assert_eq!(last_level_cache(&quota).bytes, 4 * MIB, "five CPUs of the quota fill one complex");
    assert_eq!(last_level_cache(&Console::default()), CacheSize::UNREPORTED);
}

/// The CPU's name is CPUID's brand string, else the kernel's model (a
/// console's part number), else the architecture.
#[test]
fn the_cpu_model_is_the_brand_string() {
    let mut branded = Console::default().text("hw.model", "100-000000891");
    branded.leaves.insert((0x8000_0000, 0), [0x8000_0004, 0, 0, 0]);
    // The brand string pads with spaces, then NULs, to 48 bytes.
    let mut brand = [0u8; 48];
    brand[..24].copy_from_slice(b"Example 8-Core Processor");
    brand[24..30].fill(b' ');
    for (index, chunk) in brand.chunks_exact(16).enumerate() {
        let word = |at: usize| u32::from_le_bytes(chunk[at..at + 4].try_into().unwrap());
        branded.leaves.insert((0x8000_0002 + index as u32, 0), [word(0), word(4), word(8), word(12)]);
    }
    assert_eq!(cpu_model(&branded), "Example 8-Core Processor");
    let unbranded = Console::default().text("hw.model", "100-000000891");
    assert_eq!(cpu_model(&unbranded), "100-000000891");
    assert_eq!(cpu_model(&Console::default()), format!("CPU ({})", std::env::consts::ARCH));
}

/// CPUID's identity never holds the executing core's APIC ID.
#[test]
fn the_cpu_identity_is_the_machines() {
    let mut console = Console::default().count("hw.ncpu", 16);
    console.leaves.insert((0, 0), [1, 0x6874_7541, 0x444D_4163, 0x6974_6E65]);
    let core = |apic: u32| {
        let mut console = Console { leaves: console.leaves.clone(), ..Console::default() };
        console.leaves.insert((1, 0), [0x0087_0F10, apic << 24, 0, 0]);
        cpu_identity(&console)
    };
    assert_eq!(core(0), core(7));
    console.leaves.insert((1, 0), [0x0087_0F10, 0, 0, 0]);
    assert!(cpu_identity(&console).starts_with(r#"["x86_64",16,"#), "the kernel's CPU count is part of it");
}

/// A sample's total is the flexible memory configured, its supply what of
/// it is unmapped, with nothing more the console counts for a payload.
#[test]
fn the_flexible_memory_is_the_sample() {
    let sample = memory::sample(&Console::flexible(8 * GIB, 6 * GIB));
    let supply = Supply { free_beyond_target: (6 * GIB) as i64, clean_cache: 0, cold_reclaimable: 0 };
    assert_eq!((sample.total, sample.supply, sample.page_bytes), (8 * GIB, supply, PAGE));
    assert_eq!(sample.reclaim_band, 0);
    assert!(sample.pressure.is_none() && sample.harm.is_none() && sample.wired.is_none());
}

/// The CPUs are those the system gave the process, else the quota's first.
#[test]
fn the_processors_are_the_allowed_cpus() {
    let given: BTreeSet<usize> = (11..16).collect();
    let console = Console { affinity: Some(given.clone()), ..Console::default() };
    let cpus = |processors: Processors| processors.nodes().iter().flat_map(|node| node.cores.iter().flat_map(|core| core.threads.clone())).collect::<BTreeSet<_>>();
    assert_eq!(cpus(topology::processors(&console)), given);
    assert_eq!(cpus(topology::processors(&Console::default())), (0..5).collect());
}
