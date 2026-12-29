#!/usr/bin/env bash
# Sends a payload ELF to elfldr on a PS5 and shows what it prints.
#
#   PS5_HOST=<console address> inference/ps5/send.sh <file.elf>
#
# elfldr (port 9021, or PS5_PORT) hands the payload this connection as its
# stdin and stdout, so the payload's output appears here until it exits.
set -euo pipefail

elf="${1:?usage: PS5_HOST=<console address> send.sh <file.elf>}"
host="${PS5_HOST:?set PS5_HOST to the console address}"
port="${PS5_PORT:-9021}"
[ -f "$elf" ] || { printf 'send: no file %s\n' "$elf" >&2; exit 1; }

# -t: keep reading the payload's output after the ELF is sent, until it closes.
socat -t 99999999 - "TCP:$host:$port" < "$elf"
