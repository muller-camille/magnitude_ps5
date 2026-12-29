# Second model on the PS5: Qwen4-35B-A3B-Uncensored IQ4_XS (2026-12-16)

AtomicChat's [Qwen4-35B-A3B-Uncensored-GGUF](https://huggingface.co/AtomicChat/Qwen4-35B-A3B-Uncensored-GGUF)
@ `4facfd43`, file `Qwen4-35B-A3B-Uncensored-AD-IQ4_XS-00001-of-00002.gguf` (22,629,933,344 bytes, SHA-256
`75b95aff33b71cbe5d90eb971aa3e98864f77eb46bb27321ff096f10f5f51135`). It is the same `qwen4exp` model as the
default (same 912 tensors, names and shapes, draft layer blk.40); only the quantization differs. Experts:
30 layers IQ4_XS gate/up + Q4_K down, 10 layers Q5_K, draft layer Q8_0; other weights Q8_0.

## On the PS5

| What | Where |
| --- | --- |
| download (streamed from the PC, nothing written on the PC) | `/data/models/qwen4-35b-a3b-uncensored/` |
| shard 2, mmproj, expert profile | links to the GSQ-RCO model's files (its Q8_0 n-gram table is byte-identical to AtomicChat's Q8_0 shard 2, SHA-256 `537fac73...`) |
| conversion | `prepare-uncensored.sh` (strata-ps5's `prepare-model.sh` steps; ~3 min) |
| config | `/data/build/q4/ps5/q4-uncensored.json` (`q4-uncensored.json.first` = before the memory changes) |
| switch | `q4model default` / `q4model uncensored` / `q4model` (shows the active one) |

`q4model` points `/data/build/q4/ps5/q4-active.json` at a config and restarts qwen4; the drop-in
`/etc/systemd/system/qwen4.service.d/active-model.conf` sets `QWEN4_CONFIG` to that link, so the choice also holds at boot.

## Memory (why the config differs from the default)

On the PS5 the GPU's "VRAM" is mostly the same RAM Linux uses, and IQ4_XS expert slots are 1.74 MiB (GSQ-RCO ~1.1).
With the default's settings (`--expert-cache 3000`: 3259 slots, 5.53 GiB) MemAvailable was ~330 MiB after load and the
picture reader (`vision-test.sh`, up to 0.4-1.1 GiB) made the kernel OOM-kill the engine (twice). The config now has
`--expert-cache 2000` (2369 slots, ~4 GiB, about the default's 3.78 GiB), `--resident-budget-gib 2.6`, and
`STRATA_PS5_STAGE_KEEP_MIB=1500`, `STRATA_PS5_STAGE_LOW_MIB=1100`, `STRATA_PS5_RAM_RESTORE_MIB=1500`:
MemAvailable ~1.55 GiB after load, lowest 471 MiB during `vision-test.sh`, no OOM.

## Measured (2026-12-16, final config)

- bench.py (refrigerator, 256 tokens, thinking off): 47.8 and 52.6 tok/s (default model: 76-78).
- multiturn.py, 3 turns of 5.4-5.5K-token prompts: prompt read ~570 tok/s, output 36.6-44.7 tok/s, no failures.
- A picture through the server: correct one-sentence description in 8.7 s, no memory dip.
- Answers checked by hand in English and French (facts, arithmetic start, code, a story): coherent.
- No stalls, no machine checks. Not tested: contexts beyond ~6K tokens, long runs.
