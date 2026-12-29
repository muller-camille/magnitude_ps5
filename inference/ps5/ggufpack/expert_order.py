"""The expert order ggufpack lays each layer's experts out in, from the engine's usage record.

    python3 expert_order.py <route-stats.bin> <expert-order.txt>

The record (`MAGNITUDE_ROUTE_STATS`, `engine/executor/src/experts/watcher/routes.rs`'s `usage`)
counts, for each streamed layer, how often each expert was among a row's choices and how often
each two were together. Each layer's order is a chain: it starts at the layer's most used expert,
and each next expert is the unplaced one most often chosen with the experts just placed (the last
`TRAIL`, the latest weighing most), ties to the more used. Experts used together then lie side by
side, so a step that misses several of them reads them as one run, and the most used lie first.

The output has a line per target layer: its expert stack, then its experts in their new order
(slot `i` holds old expert `e_i`). Draft layers, whose stacks may repeat targets', and layers
never routed are left out.
"""
import struct
import sys

TRAIL = 4


def read(path):
    data = open(path, "rb").read()
    assert data[:4] == b"RSTA", "not an expert usage record"
    version, layers, selected = struct.unpack_from("<III", data, 4)
    steps, rows = struct.unpack_from("<QQ", data, 16)
    assert version == 1, f"record version {version}"
    at, out = 32, []
    for _ in range(layers):
        stack, draft, experts = struct.unpack_from("<III", data, at)
        at += 12
        chosen = list(struct.unpack_from(f"<{experts}I", data, at))
        at += 4 * experts
        pairs = struct.unpack_from(f"<{experts * experts}I", data, at)
        at += 4 * experts * experts
        out.append((stack, bool(draft), experts, chosen, pairs))
    return selected, steps, rows, out


def order(experts, chosen, pairs):
    placed, left = [], set(range(experts))
    first = max(left, key=lambda e: (chosen[e], e))
    placed.append(first)
    left.remove(first)
    while left:
        trail = placed[-TRAIL:]
        weight = lambda e: sum(pairs[p * experts + e] * (index + 1) for index, p in enumerate(trail))
        best = max(left, key=lambda e: (weight(e), chosen[e], -e))
        placed.append(best)
        left.remove(best)
    return placed


def main():
    selected, steps, rows, layers = read(sys.argv[1])
    print(f"{len(layers)} layers, {steps} steps, {rows} rows, {selected} choices a row")
    lines = []
    for stack, draft, experts, chosen, pairs in layers:
        total = sum(chosen)
        if draft or not total:
            continue
        top = sorted(chosen, reverse=True)
        share = sum(top[: experts // 8]) / total if total else 0
        ordered = order(experts, chosen, pairs)
        lines.append(" ".join(map(str, [stack] + ordered)))
        if stack < 3 or stack == len(layers) - 1:
            print(f"layer {stack}: {total} choices, the most used eighth of experts takes {share:.0%}; first {ordered[:8]}")
    open(sys.argv[2], "w", newline="\n").write("\n".join(lines) + "\n")
    print(f"{len(lines)} layers' orders written to {sys.argv[2]}")


if __name__ == "__main__":
    main()
