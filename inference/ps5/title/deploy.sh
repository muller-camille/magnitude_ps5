#!/usr/bin/env bash
# Installs a built title folder on a console, over its FTP server (ftpsrv, port 2121).
#
#   PS5_HOST=<console address> inference/ps5/title/deploy.sh <title folder>
#
# The folder (from title/build.sh or launcher/build.sh) goes to /data/homebrew/<titleId>/, where
# ShadowMountPlus puts it on the home screen. eboot.bin and param.json go last, so a half-sent
# title never looks complete to it. Close the title on the console first.
set -euo pipefail

folder="$(cd -- "${1:?usage: PS5_HOST=<address> title/deploy.sh <title folder>}" && pwd)"
host="${PS5_HOST:?set PS5_HOST to the console address}"
port="${PS5_FTP_PORT:-2121}"
[ -f "$folder/eboot.bin" ] && [ -f "$folder/sce_sys/param.json" ] || { printf 'deploy: %s is no built title\n' "$folder" >&2; exit 1; }
title_id="$(basename "$folder")"

send() {
    curl --silent --show-error --ftp-create-dirs -T "$folder/$1" "ftp://$host:$port/data/homebrew/$title_id/$1"
    printf '  %s\n' "$1"
}
( cd "$folder" && find . -type f ! -name eboot.bin ! -path ./sce_sys/param.json | sed 's|^\./||' ) | while read -r file; do send "$file"; done
send eboot.bin
send sce_sys/param.json
printf '%s: /data/homebrew/%s\n' "$host" "$title_id"
