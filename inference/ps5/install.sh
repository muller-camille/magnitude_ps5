#!/usr/bin/env bash
# Installs the server on a console: the installation in /data/Magnitude that `serve` runs from
# when it is started without arguments, as the home-screen title (launcher/) starts it.
#
#   PS5_HOST=<console address> inference/ps5/install.sh
#
# Sends, over the console's FTP server (ftpsrv, port 2121):
#   /data/Magnitude/bin/magnitude-inference.elf            build.sh magnitude-ps5-server
#   /data/Magnitude/catalog/model-planner-inputs.bundle    the catalog's planner bundle (README)
#   /data/Magnitude/installation.json                      naming the payload's engine build
#   /data/Magnitude/local-models.json                      the models/ folder, unless one exists
#   /data/Magnitude/certs/ca-certificates.crt              this machine's CA bundle, for HTTPS
# The engine build is the payload's own answer to `version --json`, run through the console's
# shell server (shsrv, port 2323). Stop a running server first.
set -euo pipefail

here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
inference="$(cd -- "$here/.." && pwd)"
host="${PS5_HOST:?set PS5_HOST to the console address}"
ftp="ftp://$host:${PS5_FTP_PORT:-2121}"
root=/data/Magnitude
elf="$inference/target/ps5/magnitude-inference.elf"
bundle="$inference/target/catalog-inputs/model-planner-inputs.bundle"

fail() { printf 'install: %s\n' "$*" >&2; exit 1; }
[ -f "$elf" ] || fail "no $elf: run build.sh magnitude-ps5-server"
[ -f "$bundle" ] || fail "no $bundle: build the catalog's planner bundle (README)"

send() {
    curl --silent --show-error --ftp-create-dirs -T "$1" "$ftp$2"
    printf '  %s\n' "$2"
}
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

send "$elf" "$root/bin/magnitude-inference.elf"
send "$bundle" "$root/catalog/model-planner-inputs.bundle"
# The console has no certificate store; the server trusts this one (cli/launch.rs).
certificates="${PS5_CA_BUNDLE:-/etc/ssl/certs/ca-certificates.crt}"
[ -f "$certificates" ] || fail "no CA bundle at $certificates: install ca-certificates or set PS5_CA_BUNDLE"
send "$certificates" "$root/certs/ca-certificates.crt"

identity="$(python3 "$here/shsrv.py" --wait 20 "$host" "$root/bin/magnitude-inference.elf version --json")"
native_build="$(python3 -c '
import json, sys
for line in sys.stdin.read().splitlines():
    start = line.find("{")
    if start >= 0:
        print(json.loads(line[start:])["native_build"])
        break
' <<<"$identity")"
[ -n "$native_build" ] || fail "the payload did not say its engine build: $identity"
printf '{"schemaVersion":1,"nativeBuild":"%s"}\n' "$native_build" > "$scratch/installation.json"
send "$scratch/installation.json" "$root/installation.json"

# ftpsrv answers NLST (a names-only listing) with 502: the file names are the full listing's last
# column.
if ! curl --silent --show-error "$ftp$root/" | awk '{print $NF}' | tr -d '\r' | grep -qx 'local-models.json'; then
    printf '%s\n' '{"roots":[{"kind":"Folder","path":"/data/Magnitude/models","enabled":true}],"added":[],"hidden":[],"drafters":[]}' \
        > "$scratch/local-models.json"
    send "$scratch/local-models.json" "$root/local-models.json"
fi
printf '%s: %s, engine build %s\n' "$host" "$root" "$native_build"
