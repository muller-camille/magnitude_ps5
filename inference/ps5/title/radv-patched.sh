#!/usr/bin/env bash
# PS5_Vulkan's release RADV archive with this repository's RADV patches (patches/radv-*.patch):
# each file a patch touches is compiled again as PS5_Vulkan's release build compiled it (its
# compile_commands.json), from a patched copy, and replaces its member in a copy of the archive.
# PS5_Vulkan's checkout, build and archive are left as they are. Prints the patched archive's
# path; made again when the archive or a patch changes.
#
#   inference/ps5/title/radv-patched.sh
#
# $PS5_VULKAN names a set-up PS5_Vulkan checkout (default ~/ps5/PS5_Vulkan); the archive goes to
# $RADV_PATCHED_DIR (default ~/.cache/magnitude-ps5-radv).
set -euo pipefail

here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
vk="${PS5_VULKAN:-$HOME/ps5/PS5_Vulkan}"
sdk="$vk/.deps/native/ps5-payload-sdk"
src="$vk/.deps/work/radv-src"
build="$vk/.deps/work/radv-build-ps5-release"
archive="$vk/.deps/native/radv-release/lib/libvulkan_radeon.ps5.a"
out="${RADV_PATCHED_DIR:-$HOME/.cache/magnitude-ps5-radv}"

fail() { printf 'radv-patched: %s\n' "$*" >&2; exit 1; }
for file in "$archive" "$build/compile_commands.json" "$sdk/bin/llvm-ar"; do
    [ -e "$file" ] || fail "missing $file: build PS5_Vulkan's release RADV (tools/build-radv.sh release)"
done
shopt -s nullglob
patches=("$here"/patches/radv-*.patch)
[ ${#patches[@]} -gt 0 ] || fail "no patches/radv-*.patch"

stamp="$({ sha256sum "$archive" | cut -d' ' -f1; for patch in "${patches[@]}"; do tr -d '\r' < "$patch"; done | sha256sum; sha256sum "${BASH_SOURCE[0]}"; } | sha256sum | cut -d' ' -f1)"
if [ -s "$out/libvulkan_radeon.ps5.a" ] && [ "$(cat "$out/stamp" 2>/dev/null)" = "$stamp" ]; then
    printf '%s\n' "$out/libvulkan_radeon.ps5.a"
    exit 0
fi

work="$out/work"
rm -rf "$work"
mkdir -p "$work/src" "$work/objects"
# The files the patches touch, copied from PS5_Vulkan's source and patched.
files=()
for patch in "${patches[@]}"; do
    while read -r file; do
        [ -e "$work/src/$file" ] && continue
        [ -f "$src/$file" ] || fail "$(basename "$patch") patches $file, which $src does not hold"
        mkdir -p "$work/src/$(dirname "$file")"
        cp "$src/$file" "$work/src/$file"
        files+=("$file")
    done < <(tr -d '\r' < "$patch" | sed -n 's|^+++ b/||p')
    tr -d '\r' < "$patch" | patch -s -p1 -d "$work/src" || fail "$(basename "$patch") does not apply to $src"
done

# Each compiled with its own command in its build directory: the patched source for the original
# (its own directory still first for its quoted includes), the object under its member's name,
# and no dependency file written into PS5_Vulkan's build.
python3 - "$build/compile_commands.json" "$src" "$work" "${files[@]}" <<'PY'
import json, os, shlex, subprocess, sys

commands, source, work, files = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:]
entries = json.load(open(commands))
for file in files:
    original = os.path.realpath(os.path.join(source, file))
    matches = [e for e in entries if os.path.realpath(os.path.join(e["directory"], e["file"])) == original]
    if len(matches) != 1:
        sys.exit(f"radv-patched: {len(matches)} compile commands for {file}")
    entry = matches[0]
    arguments = entry.get("arguments") or shlex.split(entry["command"])
    member = os.path.basename(entry["output"])
    kept, skip = [], 0
    for index, argument in enumerate(arguments):
        if skip:
            skip -= 1
            continue
        if argument in ("-MQ", "-MF", "-MT", "-o"):
            skip = 1
            continue
        if argument in ("-MD", "-MMD"):
            continue
        if os.path.realpath(os.path.join(entry["directory"], argument)) == original:
            argument = os.path.join(work, "src", file)
        kept.append(argument)
    kept[1:1] = ["-iquote", os.path.dirname(original)]
    kept += ["-o", os.path.join(work, "objects", member)]
    subprocess.run(kept, cwd=entry["directory"], check=True)
PY

cp "$archive" "$work/libvulkan_radeon.ps5.a"
(cd "$work/objects" && "$sdk/bin/llvm-ar" r "$work/libvulkan_radeon.ps5.a" ./*.o)
for object in "$work"/objects/*.o; do
    count="$("$sdk/bin/llvm-ar" t "$work/libvulkan_radeon.ps5.a" | grep -cx "$(basename "$object")")"
    [ "$count" = 1 ] || fail "$(basename "$object") is $count members of the archive, not one"
done
mv "$work/libvulkan_radeon.ps5.a" "$out/libvulkan_radeon.ps5.a"
printf '%s\n' "$stamp" > "$out/stamp"
printf '%s\n' "$out/libvulkan_radeon.ps5.a"
