# ps5_dmafence: low memory under PS5 Linux, fenced until devices prove it

On this PS5 (firmware 13.60, ps5-linux loader v2.5, kernel 7.3.3 of strata-ps5), some pages that
the loader's e820 map calls System RAM refuse device DMA: the write is dropped, a correctable machine
check is logged (MCA status `dc2030000002085b`, banks 31-38, 256-byte slices of the 4 KiB page), and
the transfer completes without its data. The M.2's reads into such page-cache pages produced
zero-filled files and `Buffer I/O error`s under a heavy compile (2026-12-14, 189 pages between 150
and 280 MiB). The same refusal was described for a USB controller in
[ps5-linux-dma-bounce-fix](https://github.com/muftiomar/ps5-linux-dma-bounce-fix).

`memmap=1008M$16M` (the boot line now) keeps Linux off 16 MiB-1 GiB entirely, costing about 1 GB of
the console's 15.4. `ps5_dmafence` fences the same window but can give back the pages devices prove:

| File | What |
| --- | --- |
| `ps5_dmafence.c`, `ps5_dmafence.h` | `mm/ps5_dmafence.c` and `include/linux/ps5_dmafence.h`: `ps5_dmafence=SIZE@START` reserves the window's free memblock ranges right after the e820 map is loaded (never the kernel or initrd); `/dev/ps5_dmafence` maps fenced pages for tests; `/sys/kernel/ps5_dmafence/{window,ranges,status,bad,release}` |
| `ps5-dmafence.patch` | the kernel patch (the two files, the hook after `e820__memblock_setup()` in `arch/x86/kernel/setup.c`, `mm/Makefile`), applied by strata-ps5's `make-kernel.sh` after `gfx1013-runlist-flush.patch` |
| `ps5-dmafence-test.hip` | the boot test, in stages, the window filled with poison before each: `nvme` writes every fenced page (`O_DIRECT` reads of the M.2's first GiB, read-only); then, on the pages no stage has found bad yet, `nvme-read` reads them (`O_DIRECT` writes into a scratch file on `/data`, read back; a refused read fails with EIO), `gpu` reads then writes them (`hipHostRegister`), and `usb` writes them (`O_DIRECT` reads of a second USB disk, read-only); a page that differs anywhere is bad; machine checks logged meanwhile mark their pages bad; `--release` frees the rest |
| `ps5-dmafence-run.sh` | `/usr/local/sbin/ps5-dmafence-run`: builds the test's arguments from `/etc/default/ps5-dmafence`; runs the USB stage only for a disk on a controller listed in `xhci_pci.dma_bounce_skip` and not the root disk's, set read-only first |
| `ps5-dmafence.service` | runs it once per boot, after `/data` is mounted and before the server starts; releases only with `PS5_DMAFENCE_RELEASE=--release` in `/etc/default/ps5-dmafence` |
| `xhci-dma-bounce.patch` | [muftiomar's patch](https://github.com/muftiomar/ps5-linux-dma-bounce-fix): every xHCI controller's streaming DMA bounced through the swiotlb buffer (above the window), so no USB transfer lands in an unproven page; `xhci_pci.force_dma_bounce`, default on |
| `xhci-dma-bounce-skip.patch` | `xhci_pci.dma_bounce_skip=PCI names`: controllers left unbounced, for the USB stage only; never the root disk's |

Fail-safe: no test, a test that cannot run, an error, or a machine check outside the window
releases nothing, and the window stays fenced as `memmap=` keeps it.

### USB

A refused DMA write hangs the xHCI controller. Validation boot 1 (2026-12-15) ran the USB stage on
the root disk's own controller and the console never finished booting. Since then the USB stage
needs a second disk on the other controller. On this console the rear USB-A ports are on
`0000:20:00.4` (the root disk), the front ports on `0000:20:00.5`, and `0000:40:00.6` (Salina) carries
the wireless module. The boot line gets `xhci_pci.dma_bounce_skip=0000:20:00.5`, and
`/etc/default/ps5-dmafence` names the disk (by-id), an offset and a length of a region holding data.
The disk is only read.

## Validation, before trusting it

1. Boot the new kernel with `ps5_dmafence=1008M@16M` in place of `memmap=1008M$16M` (keep the old
   `cmdline.txt` and kernel as `-prev`), the service measuring only: Linux sees the same memory as
   with `memmap=`, the status shows the window fenced.
2. Over several boots, compare the bad-page lists (the service logs them): does the test find
   pages in 150-280 MiB, and are they the same each boot? Does any later stage (NVMe reads, the
   GPU, USB) find a page the NVMe's writes passed?
3. Enable release, then repeat the heavy compile (the engine build) watching machine checks
   (`journalctl -k | grep -c "Hardware Error"`) and zero-filled objects.

## Results

Validation boot 2 (2026-12-15; kernel with the fence, the USB bounce and the skip option), two runs 4
minutes apart, both measure-only:

| Stage | Pages | Bad |
| --- | --- | --- |
| nvme (device writes) | 258044 | 19840, both runs: `b7a0000-c45ffff` (3264), `ecf0000-ecfffff` (16), `f5e0000-1167ffff` (8352), `11800000-1380ffff` (8208), i.e. 183-312 MiB |
| nvme-read (device reads) | 238204 | 0 (first run, before the stages skipped known pages: EIO on the first refused page) |
| gpu (reads, writes) | 238204 | 0, 0 |
| usb (device writes, front port, unbounced) | 238204 | 0 |

A third run with `--release` (07:53, release on in `/etc/default/ps5-dmafence` since) found the same
set and freed the rest: `fenced 19840 bad 19840 released 238204`, RAM 14421 → 15352 MiB.

Stress after the release, same boot: no machine check and no I/O or ext4 error in any of it, and none
on a released page since.

- The engine build into a fresh directory, the server stopped (-j10, 9 min): exit 0; on disk, after
  dropping the page cache, the 74 host objects byte-identical to the server's build, and the 70 HIP
  objects different only in their `__hip_cuid_*` IDs, which depend on the build directory. But it
  used under 2.5 GB, so only ~1400 released pages ever held its data: a weak test of them.
- With the server up (it holds most of the RAM, so the kernel uses the low pages): 88% of the
  released pages already held data (mostly the model files) and up to 90% during 6 GiB of random files
  written, synced, the page cache dropped, and read back. All checksums matched, from the M.2 and from
  the page cache. The server answers correctly at 76 tok/s with its data in those pages.

- Strata's 250K needle test (docs/08-tests.md 8.2) with the released memory: the needle found, prompt
  reading 514.5 tok/s, time to first token 506 s, lowest MemAvailable 917 MiB (Strata's console:
  ~1.2 GiB). With `memmap=1008M$16M` the console had 931 MiB less: that run would have bottomed out
  near zero, and needle-guard.sh stops the server under 250 MiB. The release is what makes the 256K
  context usable here.

The refusal is by address, not by device: every page the NVMe's writes passed also passed reads and
the GPU and USB. Machine checks named only 14 (run 1) and 52 (run 2) of the 19840 pages, all inside
the set; some were logged a minute after the stage that caused them (the kernel's 300 s poll), so the
data comparison is the test, the machine-check count only a backstop.

Open risks: pages a device refuses only later than the boot test (a page that turns bad while the
console runs is not caught); anything allocated from memblock before the hook.
