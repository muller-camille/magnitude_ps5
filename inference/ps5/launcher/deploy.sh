#!/usr/bin/env bash
# Installs the built home-screen title on a console, over its FTP server (ftpsrv, port 2121).
#
#   PS5_HOST=<console address> inference/ps5/launcher/deploy.sh
#
# The title goes to /data/homebrew/<titleId>/, where ShadowMountPlus puts it on the home screen.
# eboot.bin and param.json go last, so a half-sent title never looks complete to it. Close the
# title on the console first.
set -euo pipefail

here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
inference="$(cd -- "$here/../.." && pwd)"
host="${PS5_HOST:?set PS5_HOST to the console address}"
port="${PS5_FTP_PORT:-2121}"
title_id="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["titleId"])' "$here/sce_sys/param.json")"
folder="$inference/target/ps5/title/$title_id"
[ -f "$folder/eboot.bin" ] || { printf 'deploy: no %s; run build.sh first\n' "$folder/eboot.bin" >&2; exit 1; }

send() {
    curl --silent --show-error --ftp-create-dirs -T "$folder/$1" "ftp://$host:$port/data/homebrew/$title_id/$1"
    printf '  %s\n' "$1"
}
send sce_module/libc.prx
send sce_sys/icon0.png
send eboot.bin
send sce_sys/param.json
printf '%s: /data/homebrew/%s\n' "$host" "$title_id"
