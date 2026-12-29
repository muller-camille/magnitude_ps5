# Magnitude on PS5

Native port of Magnitude's inference server to a jailbroken PS5, running on the console's own system
the way [PS5LM](https://github.com/cobanov/PS5LM) runs llama.cpp. It does not use Linux on the PS5.

**Status:**

- **M0, the toolchain, builds.** Std payloads link with the pinned Rust and the SDK.
- **M1, the console probe, ran on a console** (system software 13.60, `kern.sdk_version`
  `0x13600007`). Its findings are in [What the probe found](#what-the-probe-found).
- **M2 is under way: the server serves its API on a console.** Started from the home-screen title
  **Magnitude** ([Install and launch](#install-and-launch-from-the-home-screen)), it answers
  `/health` on port 8080 about 25 seconds later, and lists the models in `/data/Magnitude/models`
  (Qwen4-35B-A3B, UD-Q3_K_XL, 30.9 GB). That model does not load: it needs 20.8 GB resident, and
  only GPU backends stream experts (blocker 5b). The first load on a console also waits for the
  machine's measurements, which took about 20 minutes a job there.
- **The server builds and links as a payload** (`magnitude-ps5-server`, 295 MB stripped). Started
  without arguments it serves the console installation (blocker 7); from shsrv
  ([Run with arguments](#run-with-arguments)) it takes its arguments, `version --json` among them.

This file is the plan and the record: update it as each milestone lands.

## What goes on the console

Only the Rust server, `magnitude-inference` (`service/server`). It already serves the
OpenAI-compatible and Anthropic APIs and does Hugging Face downloads itself (`service/models`). The
Bun CLI and the desktop app stay on a PC and talk to the console over HTTP. Bun does not run on the
PS5.

## The console

| | Payload | Title |
|---|---|---|
| What it is | an ELF sent to elfldr (port 9021) | an fSELF `eboot.bin` in a title folder, put on the home screen by ShadowMountPlus |
| libc | Sony's, through [ps5-payload-dev/sdk](https://github.com/ps5-payload-dev/sdk) | the clean-room `libc.prx` from [PS5_Vulkan](https://github.com/mihawk-99/PS5_Vulkan) |
| GPU | none | RADV linked in (PS5_Vulkan's PS5 winsys over AGC), one unified heap |
| Memory for a model | 8.00 GiB of flexible memory configured (probe); PS5LM saw the home screen starve past about 1.6 GB | about 11.4 GB (PS5LM) |
| CPUs | 5 of 16 logical CPUs (probe: 9, 11, 13, 14 and 15) | to be measured |

Both kinds of program share these limits:

- No process spawning.
- No `dlopen`: everything is linked statically.
- FreeBSD 11 syscalls, some of them missing.
- stdin and stdout are the loader's TCP socket.
- No CA certificates on disk.
- `/data` does not support symlinks.

CPU: Zen 2. That is Magnitude's AVX2 tier (`X86V3`); there is no AVX-512.

## What the probe found

One run of `magnitude-ps5-probe` on a console through elfldr:

| Check | Result |
|---|---|
| Executable code | `CodePages` sealed RX pages that ran and returned 42; a Cranelift-compiled function ran too. `mprotect` to RX works for a payload. |
| CPUs | `cpuset_getaffinity` gives CPUs 9, 11, 13, 14 and 15 in an 8-byte mask. std's `available_parallelism` says 16: its mask is wider than the kernel's, so it falls back to `hw.ncpu`. |
| Memory | No machine-wide figure: `hw.physmem`, `hw.usermem`, `hw.realmem` (by name and by number), `vm.kmem_size` and every `vm.stats.vm` counter are missing. Flexible memory: 8.00 GiB configured, 7.97 GiB unmapped. Direct memory: none. |
| Largest `mmap` | 4.00 GiB in one mapping. |
| Page size | `hw.pagesize` 16384. |
| Caches | CPUID `0x8000_001D`: 32 KiB L1 data and instruction and 512 KiB L2 per core of two threads, 4 MiB L3 per complex of eight. |
| CPU name | `hw.model` is the board's part number, `100-000000891`, not a brand string. |
| Kernel | `kern.osrelease` `0.0-prototype`; `hw.ncpu` 16. |
| Storage | `/data`: 27.4 GiB free of 628 GiB; an 8 MiB `pread` round trip in 1.3 ms. No USB drive was plugged in. |
| Sockets | A TCP listener binds; a Unix socket pair carries a line and reports the end after a shutdown. |
| Process | `current_exe()` fails with `ENOENT`; `HOME` is unset. |

Still open: PS5LM reports the home screen starving past about 1.6 GB, yet the console configures
8 GiB of flexible memory for a payload. A load larger than 1.6 GB tells which figure holds.

## Decisions

1. **The PS5 build lives in its own Cargo workspace, `inference/ps5/`.** It depends on the engine and
   service crates by path. The main workspace, its `Cargo.lock` and the release builds never see
   PS5-only crates.
2. **Rust std is FreeBSD's std, built with `-Zbuild-std`** for a custom target,
   `x86_64-sie-freebsd` (`x86_64-sie-freebsd.json`), and linked by the SDK's `prospero-clang`.
   - The target is not named `x86_64-sie-ps5`, the SDK clang's name: crates that parse it as a
     triple, such as target-lexicon for Cranelift's host, know no `ps5` operating system.
   - Rust is the toolchain `inference/rust-toolchain.toml` pins, with `rust-src`, and
     `RUSTC_BOOTSTRAP=1` for `build-std`.
   - The FreeBSD 11 gaps are bridged by `ps5-std-rt` from
     [ps5-rust](https://github.com/neokuze/ps5-rust): `kevent`, `stat` and `dirent` layouts,
     `getrandom`, `accept4`, `clock_nanosleep`, and the SDK's syscall stubs.
3. **Licensing.** `ps5-std-rt` and the PS5 RADV port are GPL-3.0-or-later, so PS5 binaries are
   GPL-3.0. This repository's source stays Apache-2.0. GPL code is fetched at build time and never
   vendored here.
4. **One process.** Where a process cannot be spawned, the inference worker runs on a thread inside
   the server. The engine already has the parts:
   - `start_in_process` and `ChannelTransport` (`engine/src/composition.rs`,
     `engine/src/worker/transport.rs`).
   - `InProcessJobs` (`engine/src/worker/measure.rs`).

   The service gets a thread-backed launcher, chosen by target (`cfg`), never by a runtime flag.
5. **Each OS call keeps one owner, with a `ps5` implementation**
   (`cfg(target_vendor = "sie")`), never a guard at the call site. This covers:
   - host discovery,
   - thread affinity,
   - executable code pages,
   - the CPU backend's library symbols.
6. **CUDA is not compiled for the PS5**, and neither is any other `dlopen` path.
7. **Vulkan uses a static entry.** `ash` gets its entry point from the linked RADV's
   `vkGetInstanceProcAddr` (`Entry::from_static_fn`) instead of loading `libvulkan.so.1`.

## Blockers, hardest first

| # | Blocker | Where | Plan |
|---|---|---|---|
| 1 | CPU kernels are compiled at run time by Cranelift and made executable with `mprotect(PROT_EXEC)` | `seismic/backends/cpu/src/{toolchain,command}.rs`, `seismic/memory/src/lib.rs` (`CodePages::seal`) | **Resolved by the probe:** `mprotect` to RX works for a payload, and `CodePages` and Cranelift run unchanged. |
| 2 | The worker runs as a child process (`inference-worker`). So do catalog optimisation, the measurement job and Vulkan device probes | `service/server/src/worker_process.rs`, `residency/{controller,worker,optimization}.rs`, `assessment/measurement.rs`, `seismic/runtime/src/probes.rs` | Thread-backed worker (decision 4). Stopping becomes shutdown and join. GPU memory is freed by drop, not by process exit. Probes take their stored or safe defaults. **Started:** the residency and measurement workers run on a thread over a Unix socket pair (`worker_process/in_process.rs`); a kill shuts the pair down, retirement joins the thread, and a load's hold is dropped. A Vulkan device probe's process fails to start, which `seismic/runtime/src/probes.rs` already records as a failed probe that keeps its safe value. |
| 3 | `seismic-discovery` has host modules only for Linux, macOS and Windows | `seismic/discovery/src/host/mod.rs`, `pressure.rs`, `volume.rs` | **Written:** `host/ps5`, from the sources the probe found. A payload sees no machine-wide memory figure, so RAM is the process's flexible memory (`sceKernelConfiguredFlexibleMemorySize`, reported as `ps5_flexible_memory`) and a sample's supply is what of it is unmapped (`sceKernelAvailableFlexibleMemorySize`). CPUs come from `cpuset_getaffinity`, the cache from CPUID's L3, and the release from `kern.sdk_version`. No pressure events; a volume is its device number. |
| 4 | Vulkan through `dlopen` (`ash::Entry::load`), and GLSL and SPIR-V tools in C++ | `seismic/backends/vulkan/src/{instance,formation}.rs`, `glslang-sys`, `spirv-tools-sys` | Static entry (decision 7). Build the C++ with the SDK's clang and a static libc++. cc-rs passes the target's LLVM triple, which drops the SDK's C headers, so `build.sh` (and `title/build.sh`) pass the SDK's own triple after it. **Started:** in a title (`--cfg ps5_title`), `instance.rs` takes its entry points from the linked RADV archive's `vk_icdGetInstanceProcAddr`; a payload keeps the loader, which it does not find. glslang and SPIRV-Tools build for a title with PS5_Vulkan's compiler (`title/cc.sh`) and link the SDK's libc++, in `title-vulkan`. |
| 5 | The CPU backend finds C library functions with `dlsym(RTLD_DEFAULT)` | `seismic/backends/cpu/src/library.rs` | **Not a blocker:** a payload's `dlsym(RTLD_DEFAULT)` finds every library function Cranelift's programs call (`memcpy`, `memset`, `memmove`, `memcmp`, `ceil(f)`, `floor(f)`, `trunc(f)`, `nearbyint(f)`, `fma(f)`, `expf`, `logf`) in the console's libc, tested from a payload. |
| 5b | Only GPU backends stream a mixture-of-experts load's experts from storage: on the CPU backend, the only one a payload has, a load is whole in memory, and a payload has 8 GiB | `engine/executor` (expert banks) | Open. Qwen4-35B-A3B in UD-Q3_K_XL needs 20.8 GB resident, so it does not load ("experts cannot stream: cpu has no expert-streaming entries"); `--weight-cap` does not change that on the CPU. Either the CPU backend gains expert streaming, or the GPU path (M3) serves such models; a payload serves models that fit in about 7 GB. |
| 6 | The thread count comes from `available_parallelism()` (16), but a payload gets 5 CPUs. Pinning exists only on Linux | `seismic/threads/src/lib.rs`, `seismic/topology/src/processors.rs`, `engine/executor/src/experts/{landing,shortlist}.rs` **Started:** on the PS5, `seismic_threads::quota()` counts the CPUs `cpuset_getaffinity` gives (`seismic_threads::allowed`, their one owner), and discovery's processors are those CPUs. Still to do: pinning through `scePthreadSetaffinity`, and direct `available_parallelism` calls through `share()`. |
| 7 | Startup checks that `current_exe()` is the installation's `bin/magnitude-inference`, and `serve` takes its settings as arguments, which elfldr does not pass | `service/server/src/cli.rs`, `cli/{startup,installation}.rs` | **Done:** the installation is `/data/Magnitude` (`install.sh`), and on the PS5 its identity check is the engine build alone (`cli/startup.rs`). Started without arguments (the home-screen title, an ELF loader), the server runs the arguments in `/data/Magnitude/serve.args`, or `serve` with the installation's defaults, and writes what it prints to `/data/Magnitude/logs/magnitude.log` (`cli/launch.rs`). [Install and launch](#install-and-launch-from-the-home-screen). |
| 8 | `getrandom` 0.3/0.4 call `getrandom()` (FreeBSD 12+). reqwest/rustls need CA certificates. hf-hub brings `sysinfo`, `whoami`, `dirs` | `Cargo.lock` | `ps5-std-rt` supplies `getrandom`. aws-lc (rustls's crypto) seeds from `getentropy`, also FreeBSD 12+: `server/src/entropy.rs` defines it over `arc4random_buf`, and `build.sh` gives aws-lc its declaration (`include/getentropy.h`). The console has no certificate store, and without one the model store fails to open ("failed to initialize model inventory"): `install.sh` puts this machine's CA bundle in `/data/Magnitude/certs`, and the server points `SSL_CERT_FILE` at it (`cli/launch.rs`). |
| 9 | A single `mmap` tops out at 4 GiB (probe), and CPU buffers have no size cap | `seismic/backends/cpu/src/buffer.rs`, `profile.rs` | Cap allocations from discovery, so an oversized tensor is refused before `mmap` fails. |
| 10 | The model read path has no `O_DIRECT` and no page drop outside Linux | `seismic/io/src/disk/platform.rs` | **Done for `O_DIRECT`** (T5): FreeBSD's uncached reads open the file by its path with `O_DIRECT`. No page drop: a title is refused `posix_fadvise`. |
| 11 | The service's dependencies link libraries the SDK does not ship: libgeom (sysinfo's disks), libkvm and libprocstat (sysinfo's processes and swap), and the C++ runtime under libc++ | `ps5/server/build.rs`, `ps5/server/src/kvm.rs` | **Resolved:** `build.rs` links the SDK's libc++abi and libunwind, as `prospero-clang++` does, and gives the linker an empty libgeom, whose code nothing reaches. `kvm.rs` defines the kvm and procstat calls sysinfo makes. Each fails as its manual page says, so sysinfo reports no processes and no swap. |
| 12 | Two gaps in `ps5-std-rt`. Its raw system calls (`syscall6`, behind its `kevent` and `fcntl`) declare the argument registers as inputs only, and the PS5 kernel returns with r8, r9 and r10 cleared: `kevent` then reads its event count as 0 and writes events past mio's array until the stack ends, so every command that starts tokio crashed. And it replaces `opendir` and `readdir` but not `readdir_r`, which std lists directories with on FreeBSD: libc's `readdir_r` took the crate's directory handle for its own and faulted on the server's first listing (its model store) | `ps5/patches/ps5-std-rt.patch` | **Fixed here:** the patch declares the six registers clobbered (verified on the console: `version` runs from shsrv) and defines `readdir_r` on the crate's `readdir`. `setup.sh` applies it to the pinned rev in `vendor/`, which `Cargo.toml`'s `[patch]` builds. Both found from the kernel's crash report ([Debug a crash](#debug-a-crash)). Upstream `main` has the same code. |

Already fine on FreeBSD:

- The allocator policy, which is a no-op off glibc.
- Telemetry, which is off unless `MAGNITUDE_OTEL` is set.
- GGUF reads: only the header is mapped (up to 256 MiB), and tensors are read into buffers.
- `seismic-measure` and `seismic-topology`, which make no OS calls.

## Milestones

| | Milestone | Done when |
|---|---|---|
| M0 | Toolchain: `setup.sh`, the `x86_64-sie-freebsd` target, `build.sh`, `send.sh` | A std "hello" built here prints over the loader socket on a console. |
| M1 | Console probes, as a payload (**done**) | One ELF exercises Magnitude's own risky paths on the console and reports back: `CodePages` sealed RX and called, a Cranelift-compiled function called, usable CPUs, the largest `mmap`, `statvfs` and `pread` on `/data` and USB, a TCP listener. Decides blocker 1. |
| M2 | CPU server as a payload | `magnitude-inference` runs with the in-process worker and the CPU backend, and answers `/v1/chat/completions` for a GGUF under 1.5 GB in `/data/Magnitude/models`. |
| M3 | GPU server as a title | Built against PS5_Vulkan's RADV and its title runtime. A model of 8 GB or more runs on the GPU through the unified heap. |
| M4 | Packaging | A title folder for ShadowMountPlus. Configuration and models under `/data/Magnitude`. A PC-side deploy script and a guide in `docs/`. |

### M3, the server as a title

The CPU backend holds a load whole in memory, and a payload has 8 GiB: Qwen4-35B-A3B (20.8 GB
resident) needs the Vulkan backend, which streams experts (`vulkan_streaming.seismic`). The server
becomes a title, as WoWee is: an `eboot.bin` linked with PS5_Vulkan's title recipe (its SDK fork,
`app_crt`, the platform layer's heap in direct memory, RADV linked in) and started from the home
screen. No Rust title has run on a console before this, so each step proves one layer:

| | Step | Done when |
|---|---|---|
| T0 | Rust std as a title (**done**) | A Rust std program, linked by a rustc linker wrapper into a signed `eboot.bin`, starts from the home screen and prints to the kernel log. |
| T1 | The server's runtime in a title (**done**) | Threads, files under `/data`, and a tokio TCP server answering from a title (titles ignore `O_NONBLOCK` on sockets, per WoWee). |
| T2 | Vulkan in a title (**done**) | RADV, linked into a Rust title, runs a compute dispatch and reports Magnitude's Vulkan floor and how much device memory a title holds; Magnitude's Vulkan backend discovers it (static entry, decision 7), opens it and runs its probes' kernels (`title-vulkan`, below). |
| T3 | The server as the Magnitude title (**done**) | `magnitude-inference` is `PPSA99630`'s `eboot.bin` and answers `/health` (`title/build.sh magnitude-ps5-server launcher/sce_sys`): ready 8 s after launch, `{"status":"ok","ready":true,…}`. Its device probes and measurement needed a process of their own, which a title cannot start: T4 runs them in the title. |
| T4 | Qwen4 on the GPU (**done**, 2026-12-13) | A chat completion from Qwen4-35B-A3B (UD-Q3_K_XL), its experts streamed from the SSD, at the model's whole context (262,144 tokens): HTTP 200 after 471 s from the title's start of the load, 33 prompt tokens in 34 s and 64 tokens at 1.2 tokens/s ("The PlayStation 5 is a home video game console developed by Sony Interactive Entertainment, …"). It took fitting the plan's 10.9 GB into the 12 GiB pool beside the service itself (below). |

| T5 | Qwen4 at a usable speed (in progress) | Where T4's 1.2 to 1.6 tokens/s goes, and the biggest cost fixed (below). The model's first shard rewritten layer by layer (`ggufpack`): 4.57 tokens/s and the first token in 9.3 s, from 1.59 tokens/s and 30.5 s. With a title's stacks at 5 MiB, its blocking pool capped and model reads past the cache (`O_DIRECT`): 16 of the widest layer's 256 experts resident (5.01 GB, from 8 and 4.49 GB), 5.07 GB read from the SSD for the request (from 7.19 GB), 6.08 tokens/s, the first token in 10.3 s. On ISTA-DASLab's GSQ-RCO IQ3_XXS quantization with the context at 32K tokens: 76 of 256 experts resident, 12.16 tokens/s and the first token in 5.1 s; with the model's draft layer, 13.66 tokens/s, the first token in 3.2 s, 1.85 GB read. |

What T5 has found so far (2026-12-13):

- Steady state on the loaded model: 36 prompt tokens in 30.5 s, 128 tokens at 1.59 tokens/s. The
  engine's counters: 8.03 GB of experts read from the SSD for the request, the drive busy 93% of
  the time, 107 MB/s; 8,924 landings of 0.81 MB on average, each 34 ms (1.5 ms of it the reading
  thread's CPU time), eight at once (the conveyor's records).
- `/data` itself is fast for sequential reads and slow for scattered ones. `readbench`
  (`magnitude-ps5-readbench`, a payload; its arguments from `/data/readbench.args` when elfldr
  starts it) read a Qwen4 shard sequentially at 1.7 to 2.7 GB/s (1 to 16 MiB reads, 1 to 32 in
  flight, through the cache or `O_DIRECT`), 3.85 GB/s from the cache, and kept 1.2 to 2.0 GB/s
  while the title decoded. Reads at places spread over the file, as experts lie: 256 KiB at
  69 to 89 MB/s, 832 KiB at 137 to 186 MB/s, 4 MiB at 250 to 305 MB/s, 32 in flight no faster
  than 8, each read some 3 ms plus its bytes at about 350 MB/s, one after another. The engine's
  34 ms landings are that curve. The title reads as fast as a payload (its startup check: 1.7 to
  2.7 GB/s; into memory mapped for the CPU and the GPU as RADV maps it, 3.4 GB/s), its threads
  are not starved (a read watch beside the decode, with the title using one core of 16, read
  50 to 270 MB/s, sharing the engine's queue), and the engine's storage probe timed the page cache
  (4.3 GB/s: on FreeBSD its page drop does nothing), so the planner takes streaming for cheap and
  keeps 8 of 256 experts resident.
- The reads' distance is the cost, not their number: random reads of 832 KiB came at 2 GB/s within
  256 MiB of a file, 440 MB/s within 2 GiB, 155 to 186 MB/s over 11 GB, through the cache or
  `O_DIRECT` alike (libkernel's asynchronous reads, `sceKernelAio*`, were slower still: 50 to
  128 MB/s). Qwen4's first shard keeps each layer's gate and up experts together and every
  layer's down experts in a region of their own, 9.4 GB on: every expert streamed was two reads
  that far apart.
- `ggufpack` (`magnitude-ps5-ggufpack`, a payload; `<input> <output>` from `/data/ggufpack.args`)
  rewrites a GGUF on the console with each layer's tensors together: the header byte for byte but
  for the tensors' offsets, each tensor's bytes copied whole and read back to compare (911 tensors,
  18,463 MiB, 132 s, checked in 39 s). Layer 0's gate and down experts went from 9.4 GB apart to
  220 MiB. The original shard is kept in `/data/models-original`. With the rewritten shard the
  engine streamed 7.19 GB at 333 MB/s (10.8 ms a landing, from 34), and the same request
  (35 prompt tokens, 128 out) took 9.3 s to the first token and decoded at 4.57 tokens/s.
- A rewritten shard is a new local model to the engine (`local:qwen4-35b-a3b-q3_k_m:2be749daf6c3`,
  its id a sample of the files' content): not the catalog's release, so the engine explores the
  model's own draft layer (blk.40), whose head qualification failed ("dimension `PT` is 1, but the
  native implementation was prepared for 4": the draft head reads one stream, the readout kernel
  was prepared for the target head's four). `/data/Magnitude/local-models.json` attaches no
  drafter to it (`{"modelId": …, "drafter": {"_tag": "None"}}`). Its default reasoning effort is
  `high`: a request turns thinking off with `reasoning_effort: "none"` (or
  `chat_template_kwargs: {"enable_thinking": false}`); the chat API has no `reasoning` object,
  and one is ignored.
- `seismic-threads` gives every thread a 9 MiB stack, four times the deepest need measured, as
  address space only its touched pages commit. A title's stacks are direct memory taken whole:
  the fifty threads of a loaded model held 450 MiB, and Tokio's blocking pool (512 threads), which
  an assessment's blocking calls grew to some 500, 4.5 GiB at once. A title's stacks now hold the
  needs twice (5 MiB) and its blocking pool four threads for each thread of the process's share.
- `seismic-io` reads a model past the cache on FreeBSD too (`O_DIRECT`, by the file's path): the
  storage probe timed the page cache, which a title cannot drop pages of.
- The system's page cache is no expert cache: with the title running, a 1 GiB region read and read
  again came back at the storage's 2 GB/s, not the cache's 3.8.
- The engine reads experts ahead of demand from hints, which a draft's routes give the pass that
  verifies it: without a drafter the request above took 19 hinted reads, and the drive was idle a
  quarter of the time. The draft head's readout kernel was prepared over every residual stream
  (`PT` 4) where its graph, its progressive readout and its qualification read the exit site's one
  collapsed row (`InputForm::PLAIN`): `native/preparation.rs` now prepares it in the head's
  `readout_form`, and the head qualified. Its program then failed to build ("argument 6 of
  `attention_project` takes a RepresentationId#3ea66b24 tensor [0, 2048], bound a
  RepresentationId#44ec6a02 tensor": an empty attention weight of the head bound in another
  element). The head's priming graph (key and value only) took its projection from the native
  entries prepared key and value only, whose absent indexer query is the query's element, but
  from the attention's own in the element check (`programs/native_head.rs`), whose is the
  indexer's: the check now takes a key-value-only projection too, and the head drafts. With most experts on the SSD it costs more than it gives (the
  same request at 5.06 tokens/s, from 6.08): each guessed token routes to experts of its own,
  read like the rest.
- The engine counts how each layer's experts are used when `MAGNITUDE_ROUTE_STATS` names a file
  (`experts/watcher/routes.rs`'s `usage`, streamed through a 64 KiB buffer: built whole, its
  10.8 MB once took a 16 MiB block the title did not have), which the title sets while
  `/data/Magnitude/logs/route-stats.on` exists. Over ten varied prompts (2,304 tokens) the busiest
  quarter of a layer's experts took 66% of its choices and 8 to 24 experts were never chosen.
  `ggufpack` takes a third argument, each layer's expert order (`expert_order.py`: the most used
  first, then the ones most chosen with those just placed), and moves the router's rows and the
  three expert stacks' slices to match. The same request then read 4.89 GB and decoded at
  6.37 tokens/s, from 6.08. The output is not bit-identical (a greedy answer differs from the
  tenth token: a layer adds its experts' outputs in their order, which now rounds differently),
  though the engine is deterministic run to run.
- [strata-ps5](https://github.com/armen181/strata-ps5), Linux on the PS5 with 14.4 GiB and the M.2
  drive, reports 60 to 75 tokens/s on the same model: ISTA-DASLab's GSQ-RCO IQ3_XXS quantization
  (12.1 GB of experts, 3.25 bits a weight, against UD-Q3_K_XL's 16.6 GB), about half its experts
  in memory, each expert one contiguous read, and the draft layer verified three tokens at once.
  Its first shard (`Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf`, 15.5 GB, its SHA-256
  checked) is in `/data/Magnitude/models/Qwen4-35B-A3B-GSQ-RCO-GGUF/IQ3_XXS`, with UD's second
  shard moved beside it (the same `per_layer_token_embd`, [128, 160003584], in IQ4_NL where
  theirs is Q8_0). The engine supports all seven of its expert formats; its first load prepares
  their kernels (17 minutes, cached after).
- At the model's declared context (262,144 tokens) the attention cache takes 3.27 GB: the
  assessment packed the plan to the title's 12.71 GB, the load found 11.32 GB and refused it
  ("not enough host RAM right now"). `serve --context-tokens 32768` (from `serve.args`, which the
  title installs from `logs/serve.args`, the one folder of the installation the console's FTP
  server and shell may write; an empty one restores the defaults) leaves room for 76 of a layer's
  256 experts. The same request: the first token in 5.1 s, 128 tokens at 12.16 tokens/s, 2.67 GB
  read from the SSD (4.8 ms a landing).
- With the experts mostly resident, the draft layer pays: the engine's own drafter (`Auto`) took
  the same request to 13.66 tokens/s and its first token to 3.2 s, reading 1.85 GB (70 experts
  resident, the drafter taking the rest). Its first load tuned the draft's kernels (10 minutes,
  cached after).

What T2 (`title-vulkan`, `PPSA99632`) reported on the console, 13.60:

- The device: "PlayStation 5 GPU (RADV NAVI21)", Vulkan 1.4.354, radv Mesa 26.2.0, 220 device
  extensions; one graphics and compute queue and four compute queues. Magnitude's floor is met,
  all 35 requirements. Subgroups of 32 to 64 lanes, 64 KiB of shared memory, fp16; no 8-bit dot
  product acceleration, and no `VK_KHR_cooperative_matrix` (RDNA2).
- Memory: a 4 GiB host-visible heap and an 8 GiB device-local one, both out of the title's 12 GiB
  of direct memory. One title held 11.5 GiB of device-local allocations (23 of 512 MiB) before
  RADV refused one; the title's heap (`malloc`) draws on the same pool.
- A compute dispatch over 4 Mi values was right; 20 more ran at 253 GB/s.
- The backend opened the device in 1.1 ms, and `rte_32_division` answered 1 in 203 ms: a kernel
  formed by glslang, sealed, validated by SPIRV-Tools and dispatched. The register probes find no
  "Register Count" statistic in RADV's pipeline statistics, and the cooperative-matrix probes no
  cooperative matrices: they keep their safe values.

T0 and T1 ran again on the shared link: T1's server answered 20 of 20, and every T0 check passes
once three gaps the console showed were closed in `title-rt`: the platform's `readdir` leaves an
entry's name length 0, which std reads names by; its `futimens` calls `futimes`, which a title may
not (ENOSYS), so `futimens` sets times by the path `open` remembered; and libkernel's `lstat` is
refused to a title (EPERM, as `access` is), which std's `remove_dir_all` and the platform's
`fstatat` call, so `lstat` answers with `stat` (`/data` holds no links for them to differ on).

What T3 took, beyond T0 to T2 (each found on the console):

- A title's start code passes arguments of its own (two), which the service read as its command
  line: `cli/launch.rs` takes none in a title (`ps5_title`), and serves the installation's defaults.
- A title may not exit (SIGSYS, as T0 found): `title-rt` wraps `exit` and `_exit` to write the code
  to the kernel log and keep the title open, idle. A title's standard output and error reach no
  terminal either: `title-rt`'s `write` copies them to the kernel log, where the service's
  startup steps (`console_step!`) and logs show.
- The installation's engine build (`installation.json`'s `nativeBuild`) cannot come from
  `version --json`, which a title cannot be run with: the title writes it to the kernel log at
  start (`[magnitude] native build …`), and `installation.json` is written from that.
- A title runs as user 1, and a payload as root: what a payload made under `/data/Magnitude`
  (the service's private folders, mode 0700) a title could not enter, nor change the mode of
  (`set_permissions`: EPERM). The installation belongs to user 1 (shsrv's `chown 1`, every entry,
  deepest first: root's own access goes by owner on the console too).
- libkernel takes thread stacks from flexible memory, 448 MiB for the whole title, which the
  service's 9 MiB stacks exhausted before its port opened: a thread was refused, and Tokio's
  blocking pool waited on it for ever (every `tokio::fs` call). `title-rt` gives every thread its
  stack from direct memory (`threads.rs`, in place of the platform layer's, which moved only
  stacks under 2 MiB), and answers std's guard check (libkernel reports no guard for a placed
  stack). T0 checks it: 16 threads of 9 MiB leave flexible memory as it was.

What T4 has taken so far (2026-12-12 and 13, under OnionHEN, the title in its app-jailbreak
list):

- The device probes and the measurement job ran in processes of their own; a title starts none,
  nor finds its executable (`kern.proc.pathname` is refused). The probes run in the title, on the
  device opened once for them (`seismic/runtime`'s catalog, `ps5_title`), and the workers on
  threads, as a payload's do. The measurement now opens the GPU and reports; storage reads 64 MiB
  in 18 ms from the page cache.
- Free memory is every free run of direct memory: libkernel reports only the largest run in a
  range, and once the title has allocated and freed, the free memory lies in several
  (`seismic/discovery`'s `free_direct`). The Vulkan heaps' budget (RADV's) stays the largest run,
  which a device allocation needs whole.
- C and C++ `thread_local` objects are emulated in a title (no ELF TLS), and Clang's builtins
  freed a thread's objects in the first round of its key destructors, where the platform's
  `cxa.c` ran their C++ destructors after: the chat templates' `thread_local` vector was destroyed
  on freed memory as a tokio thread ended (SIGSEGV at 0xffffffffffffffe0, in the model load).
  `title-rt`'s `tls.rs` gives `__emutls_get_address` and `__cxa_thread_atexit_impl` one record per
  thread, whose exit runs the destructors first and frees the objects after.
- The platform heap (dlmalloc, 16 MiB segments over eight arenas) keeps a segment while one block
  in it lives: the measurement and the load allocate gigabytes of Rust blocks of 256 to 512 KiB
  (2.4 GiB at their peak), after which the heap held 3 to 4.5 GiB of direct memory that Rust no
  longer used. `title-rt`'s `Allocator`, the server's global allocator, gives each block of
  256 KiB or more direct memory of its own, freed to the system with it; the heap's peak fell to
  1.8 GiB. `seismic-memory`'s maps of 1 MiB or more are direct memory of their own too, as `mmap`
  would be.
- The load's execution plan needs 10.67 GB (9.94 GiB) of device memory, 3.27 GB of it the
  conversation state at the model's whole served context (262,144 tokens), and the engine plans
  against RADV's budget, the largest free run of the pool's 12 GiB. A call-site tally of Rust's
  blocks of their own (return addresses from `_Unwind_Backtrace`) found 2.7 GiB of copies of
  the model's n-gram token map (one per block split, class and pass, 256 to 512 KiB each) during
  the model's assessment: `operators::ngram::graph`'s tables of 64 KiB or more are now one shared
  table per content, and Rust's peak fell from 3.2 to 0.9 GiB. The CPU's direct memory (the
  heap's segments, Rust's blocks of their own, seismic's maps) now comes from the top of the pool,
  the highest run with room (`title-rt`'s `direct.rs`), and RADV's from the bottom: placed first
  fit among the GPU's, freed CPU memory split the pool into 50 to 180 runs. With both, planning
  passed (2026-12-13), and the plan keeps 8 of the widest routed layer's 256 experts resident
  (4.49 GB of weights). The worker that then loads after the kernels' tuning (5 minutes, 48
  entries) was refused 0.5 GiB short: the tuning's compiles had grown the heap (dlmalloc, its
  segments returned only once empty) to 2 GiB for 0.65 GiB of blocks. The title heap is now
  `title-rt`'s `heap.rs` over the platform's dlmalloc: segments of 1 MiB, a unit apart so dlmalloc
  never joins two, blocks of 1 MiB or more mapped on their own, four arenas, trimmed every 15 s.
  With it the heap kept 1.5 GiB for 1.2 GiB of blocks, planning and graph planning passed, and the
  load began importing the model.
- RADV shows the pool an APU's way: a 4 GiB GTT heap (host-visible) and an 8 GiB device-local one,
  the free memory split between their budgets a third and two thirds. PS5_Vulkan's heap report
  (`radv_query_heap_info`) gave the driver's own allocations as both VRAM and visible VRAM and
  none as GTT, so the GTT heap's budget left out its own usage, which the engine then took from it
  again: the import's upload blocks were refused (1.98 of a 2.02 GB budget) with 7 GiB of the pool
  free in one run. `patches/radv-ps5-heap-usage.patch` counts the driver's allocations once, on
  the heap of their domain, as amdgpu reports an APU's, and counts as free every free run of
  4 MiB or more (the engine's least Vulkan block is 3 MiB), not the largest alone: a burst of 4.5 GiB of C blocks of 8 to 16 MiB during the
  controller's assessment left the pool's 10.7 GiB free in runs of 6.5 GiB and less, and the
  controller then priced the load against 6.86 GB. `title/radv-patched.sh` compiles the files the
  patch touches as PS5_Vulkan's release build did and puts them in a copy of its archive, which
  `title/build.sh` links. RADV's single heap for an APU (`radv_enable_unified_heap_on_apu`, as
  PS5LM has it) made the engine's assessment find the model fits at no context: the engine reads
  an integrated GPU's host-visible heaps as its host memory.
- With these, the load passed and Qwen4 answered (T4, above).
- Still open: speed (1.2 tokens/s, 34 s to the first token; the experts come from the SSD through
  cached reads, and the plan keeps few resident), the load's 7 minutes of planning and tuning,
  and thread stacks. The call-site tally names the heap's blocks of 8 to 16 MiB: thread stacks,
  which `title-rt`'s threads take from the heap whole (a title's stack is committed direct
  memory, not reserved address space). The assessment's `spawn_blocking` calls grow tokio's
  blocking pool (up to 512 threads) to some 500 threads at once, 4.5 GiB of stacks, which split
  the pool when they end.
  While the load reads the model (cached reads: no direct I/O), the system UI missed its heartbeat
  for up to 16 s; at 81 s the system kills it, which happened once (2026-12-12). An earlier build
  ran out of descriptors after hours (`accept`: too many open files); the title now logs its
  descriptors every 15 s with its memory. The current build, idle after a refused load, held 37
  descriptors and the same memory for three hours (2026-12-13), with no stall of the system UI.

`title/build.sh <package> <sce_sys folder>` builds a crate of this workspace as a title, and
`title/deploy.sh <folder>` installs it; `title-hello` (`PPSA99631`, "Magnitude T0") is T0 and T1's
test, `title-vulkan` (`PPSA99632`, "Magnitude T2") T2's. Rust is built for the same target as a
payload. `title/link.sh`, rustc's linker for titles, links it with PS5_Vulkan's title recipe and
its RADV recipe (`tools/radv-link.sh`: the SDK fork's platform layer bound to libc's names, its
heap in direct memory, its thread stacks), and converts and fake-signs it. A crate whose build
script passes the link argument `--ps5-title-radv` gets RADV too (`RADV_ARCHIVE`, by default
PS5_Vulkan's `radv-release`), and takes Vulkan from its `vk_icdGetInstanceProcAddr`
(`ash::Entry::from_static_fn`). Crates link `title-rt` (`ps5-title-rt`, this repository's) in
place of `ps5-std-rt` (`--cfg ps5_title`).

Rust and RADV's C share one libc in a title, so Rust builds libc in FreeBSD 11's layouts, the
modules' own: std's copy (libc 0.2.175) reads `RUST_LIBC_UNSTABLE_FREEBSD_VERSION=11`, crates.io's
newer one `--cfg libc_unstable_freebsd_version="11"` (`title/build.sh` sets both). T0 and T1
passed with an earlier link that converted FreeBSD 12's layouts around libkernel's calls
(`--wrap`) and defined the directory and `*at` calls in `title-rt`; the shared link has been
built and its imports checked against the console's modules, but has not run on the console yet.
What a title showed it needs, on 13.60:

| Found in a title | What the link and `title-rt` do |
|---|---|
| Its own code may not make a system call: `syscall` stops it with `SYSTEM_ILLEGAL_FUNCTION_CALL` (`ps5-std-rt`'s raw calls did) | Nothing in it makes one; every call goes through a module's export |
| libkernel's `stat`, `lstat`, `fstat`, `getdirentries` and `kevent` use FreeBSD 11's layouts | libc in FreeBSD 11's layouts calls the old versions' names (`stat@FBSD_1.0`), which no stub's unversioned names match: `link.sh` binds each to `title-rt`'s forwarder to libkernel's call, or to the platform's (`fstatat`, `readdir`) |
| No module gives a title `arc4random_buf`, `clock_nanosleep`, the directory functions, `fstatat`, `openat`, `unlinkat` or `futimens` | The platform layer's (the RADV recipe binds them): the `*at` calls on the paths of directories `openat` opened, checked by device and inode |
| No module gives a title `getrandom`, `accept4`, `pipe2`, `readlink`, `dl_iterate_phdr` or `isatty`; libSceLibcInternal's `realpath` and `getcwd` reach a module titles lack; `getaddrinfo` is libScePosixForWebKit's, which titles lack (and the platform's reads numbers alone) | `title-rt` defines them: `getrandom` and `getentropy` from `kern.arandom` (TLS keys; the platform's `arc4random` is not for keys); `realpath` without links; `getaddrinfo` reading numeric addresses and asking the console's resolver (libSceNet's `sceNetResolverStartNtoa`) for names |
| std calls that only libkernel_sys's and libScePosixForWebKit's stubs name, a title's imports of which are null: `fork`, `setsid`, `setpgid`, `setgid`, `chroot`, the `chown` calls, `linkat`, `mkfifo`, `getpeereid` (kept by RADV's link, which keeps every section); libc++'s `std::filesystem` (`link`, `pathconf`), which the backend's C++ tools bring; and RADV's `mkstemp` | `title-rt` refuses them (`ENOSYS`, `EPERM`, `ENOTSUP`), and `pathconf` answers FreeBSD's name and path limits; `mkstemp` is the platform's `mkstemps`. std's weak references to `posix_spawn_file_actions_addchdir(_np)` are null, which std tests for |
| `fcntl` refuses `F_GETFD` and `F_SETFD` (EINVAL), and `F_DUPFD`; `dup` of a kqueue is refused (EPERM), which tokio's I/O driver needs (mio clones its kqueue) | Close-on-exec reads as set and sets as done (a title runs no other program); a kqueue's duplicate is the same descriptor, `close` (wrapped) closing it with its last holder |
| The service's dependencies call what no module gives a title: sysinfo's user, group, mount, load and disk-statistics calls (libgeom, libdevstat, `kenv`), aws-lc's `minherit`, `getpgrp`, `dup3`, the `*at` calls `faccessat`, `readlinkat`, `fchownat`, `symlinkat` and `mknodat`, `posix_fadvise`, `statfs`; and optional hooks by weak reference (aws-lc's `OPENSSL_memory_*`, `sdallocx`, a C++ thread-local initializer) | `title-rt` gives each the answer of a title with nothing to report (no users, mounts or statistics; refusals with `EPERM`, `ENOTSUP` or `ENOSYS`), `dup3` and `getpgrp` on `dup2` and `getpid`, `faccessat` on the platform's `access`; the server crate answers sysinfo's libgeom and libdevstat; the weak hooks are null |
| `F_SETFL` on an accepted socket is refused | Accepted sockets keep the listener's `O_NONBLOCK` (FreeBSD's accept), and `FIONBIO` sets it otherwise |
| A title starts no process and cannot find its own executable (`kern.proc.pathname`) | The device probes run in the title, and the workers on threads |
| C and C++ thread-local objects are emulated; Clang's builtins free them before the platform runs their destructors | `title-rt`'s `__emutls_get_address` and `__cxa_thread_atexit_impl` (`tls.rs`; `link.sh` drops the recipe's binding) |
| The platform heap keeps freed space in segments one live block holds | Rust's blocks of 256 KiB or more, and seismic's maps of 1 MiB or more, are direct memory of their own |

## Set up the toolchain

On x86-64 Linux or WSL:

```sh
inference/ps5/setup.sh
```

The script does not use `sudo` and does not edit shell startup files. It does four things:

- Checks for the host tools. If one is missing, it prints the `apt` command that installs it.
- Installs the pinned Rust toolchain with `rust-src`.
- Downloads PS5 payload SDK v0.50 into `~/.local/share/ps5-payload-sdk` (or `$PS5_PAYLOAD_SDK`),
  checked against its published SHA-256.
- Fetches `ps5-std-rt` at the pinned rev into `inference/ps5/vendor/` (not versioned) and applies
  `patches/ps5-std-rt.patch` (blocker 12). Run it again when the rev or the patch changes.

On WSL, the console must be reachable from Linux. Mirrored networking (`networkingMode=mirrored`
under `[wsl2]` in `%USERPROFILE%\.wslconfig`) puts WSL on the PC's own network.

## Build and run

```sh
inference/ps5/build.sh                       # magnitude-ps5-probe -> inference/target/ps5/magnitude-ps5-probe.elf
PS5_HOST=<console address> inference/ps5/send.sh inference/target/ps5/magnitude-ps5-probe.elf

inference/ps5/build.sh magnitude-ps5-server -j 4   # -> inference/target/ps5/magnitude-inference.elf
```

The server is the whole engine. In a WSL with 6 GiB of RAM it built at `-j 4`, and ran out of memory
at cargo's default job count.

- `build.sh [package]` builds one binary of this workspace for the console:
  - `-Zbuild-std` with `RUSTC_BOOTSTRAP=1`;
  - the SDK's `prospero-clang` and `prospero-clang++` for every C and C++ dependency;
  - output stripped into `inference/target/ps5/`.

  Cargo's own output stays under `~/.cache/magnitude-ps5/target` (or `CARGO_TARGET_DIR`), off a
  `/mnt/c` checkout.
- `send.sh` needs elfldr listening on the console (port 9021, or `PS5_PORT`). The payload's output
  comes back on the same connection.

The probe prints one line per check, `ok <check>: <facts>` or `no <check>: <error>`, and `done` at
the end. The executable-code checks run last. Each prints `.. <check>: written, sealing` and then
`sealed, calling` before the step that can crash, so where the output stops tells which step
failed.

### Run with arguments

elfldr starts a payload with no arguments. A console that also runs ps5-payload-dev's ftpsrv and
shsrv can keep the payload on disk and start it with arguments:

```sh
curl -T inference/target/ps5/magnitude-inference.elf \
    ftp://<console address>:2121/data/Magnitude/bin/magnitude-inference.elf
socat - TCP:<console address>:2323    # shsrv; then type:
/data/Magnitude/bin/magnitude-inference.elf version
```

The payload's output comes back in the shsrv session. Copying the 295 MB server takes seconds over
FTP. Copying it with `scp` through the zsshd SSH payload stalled after 3 MB.

A program shsrv started keeps running once its session ends (it is re-parented to init), but only
once it runs: closing the session while shsrv still loads the 295 MB server cancels the start.

### Install and launch from the home screen

The console runs ps5-payload-dev's ftpsrv and shsrv, and ShadowMountPlus, which puts the title
folders in `/data/homebrew` on the home screen.

```sh
inference/ps5/build.sh magnitude-ps5-server -j 2
PS5_HOST=<console address> inference/ps5/install.sh    # the installation in /data/Magnitude
inference/ps5/launcher/build.sh                        # the title, with PS5_Vulkan's toolchain
PS5_HOST=<console address> inference/ps5/launcher/deploy.sh
```

`install.sh` needs the catalog's planner bundle, built on the host with
`cargo run -p magnitude-service-catalog-tool -- build-bundle --output target/catalog-inputs/model-planner-inputs.bundle --model-store ~/.magnitude/models --cache-root ~/.magnitude/cache`
(in `inference/`). It sends the server, the bundle, this machine's CA bundle and a
`local-models.json` naming `/data/Magnitude/models`. Then it writes `installation.json` with the
engine build the payload reports on the console (`version --json`, through shsrv).

The title, **Magnitude** (`PPSA99630`, `launcher/`), is a few kilobytes of C. It starts the server
by typing its path into shsrv on the console's own address, or, without shsrv, by handing the ELF to
elfldr (9021) or HyperHEN's loader (9020). It keeps that session open until the server answers on
port 8080, then shows a notification. A title may not make the exit system call (libkernel raises
SIGSYS, which the console reports as a crash), so it stays open, idle: the PS button returns to the
home screen, and the server runs on when the title is closed. The title is built with
[PS5_Vulkan](https://github.com/mihawk-99/PS5_Vulkan)'s title toolchain ($PS5_VULKAN, default
`~/ps5/PS5_Vulkan`, set up as its README says; the Vulkan driver is not needed), so it links
GPL-3.0-or-later code like the payloads.

Started without arguments, the server runs `serve --bind 0.0.0.0:8080` with the installation, a
store in `/data/Magnitude/store`, a cache in `/data/Magnitude/cache` and the local models
configuration. `/data/Magnitude/serve.args` replaces those arguments: words separated by spaces or
lines, `#` starting a comment line. Port 8080 then answers anyone on the console's network.

Models go in `/data/Magnitude/models` (any folder layout; the server finds GGUF files there). The
catalog's Qwen4-35B-A3B in UD-Q3_K_XL (two files, 30.9 GB, from `unsloth/Qwen4-35B-A3B-GGUF`) took
seven minutes over FTP.

On this console's jailbreak, elfldr stops accepting connections once pldmgr has loaded its
payloads, and a connection held open while a title waited left it the same way: shsrv is the
dependable way in.

### Unpack a 7z archive

`unpack7z` (`inference/ps5/unpack7z`) extracts a 7z archive on the console, for example a model
copied there compressed. It decodes what 7-Zip writes: LZMA, LZMA2, PPMd, BZip2, Deflate, the BCJ
filters and AES-256 (`-p`). It uses sevenz-rust2 0.20, the last release the pinned Rust builds.

```sh
inference/ps5/build.sh ps5-unpack7z -j 2   # -> inference/target/ps5/unpack7z.elf, under 1 MB
curl -T inference/target/ps5/unpack7z.elf ftp://<console address>:2121/data/Magnitude/bin/unpack7z.elf
# then in shsrv:
/data/Magnitude/bin/unpack7z.elf /data/models.7z [destination] [-p <password>]
```

The destination defaults to the archive's path without `.7z`. Files there are overwritten. Every
file's checksum is verified as it is written. An entry whose name leads out of the destination
(`..`) is refused. Started from elfldr, which passes no arguments, it prints its usage.

On a console, archives made by 7-Zip with each method extracted identical to their sources. A 5 MB
random file took 0.1 s with LZMA2 and 23 s with PPMd, which is slow on data that does not compress.
On a host, `cargo test -p ps5-unpack7z` in this workspace runs its tests.

### Debug a crash

The server's own crash report gives the signal and the faulting address, but no registers or
stack on this platform. The kernel's report has the registers: read the kernel log from
ps5-payload-dev's klogsrv (`socat -u TCP:<console address>:3232 -`) while the crash happens.

The payload's code is not in the report's list of libraries, so its program counter must be made
relative to the load base by hand. Under shsrv the server loaded at `0x200004000`. A program
counter minus that base is an address in the unstripped binary, which
`~/.cache/magnitude-ps5/target/x86_64-sie-freebsd/release/magnitude-inference` keeps for
`llvm-symbolizer` and `llvm-objdump`. Check a base before trusting it: the instruction at the
address must be the one that faulted, given the report's registers and faulting address.
