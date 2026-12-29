#!/usr/bin/env bash
# Builds Magnitude's home-screen title into inference/target/ps5/title/<titleId>/.
#
#   inference/ps5/launcher/build.sh
#
# A title is not a payload: it is linked with PS5_Vulkan's title toolchain (its SDK fork, title
# entry point and libc module) and converted and fake-signed into eboot.bin, the way PS5_Vulkan's
# own titles are. $PS5_VULKAN names that checkout (default ~/ps5/PS5_Vulkan), set up as its
# README says (`tools/setup-native-dependencies.sh`, then `make app`); the Vulkan driver is not
# needed. The result links GPL-3.0-or-later code (the README's decision 3).
set -euo pipefail

here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
inference="$(cd -- "$here/../.." && pwd)"
vk="${PS5_VULKAN:-$HOME/ps5/PS5_Vulkan}"
sdk="$vk/.deps/native/ps5-payload-sdk"
native="$vk/tooling/native"
tool="$vk/build/host/ps5-native-tool"

# Loader and container constants of PS5_Vulkan's titles (its tools/build.sh).
module_sdk=0x02000009
companion_sdk=0x08050001
fself_magic=0x1D3D154F

fail() { printf 'launcher: %s\n' "$*" >&2; exit 1; }
for file in "$sdk/bin/prospero-lld" "$vk/tooling/prospero-clang18" "$tool" "$native/app_crt.cpp" \
    "$native/ps5-pie.ld" "$native/app-symbols.map" "$vk/runtime/libc.prx"; do
    [ -e "$file" ] || fail "missing $file: set PS5_VULKAN to a set-up PS5_Vulkan checkout"
done

param="$here/sce_sys/param.json"
title_id="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["titleId"])' "$param")"
build="$inference/target/ps5/launcher"
out="$inference/target/ps5/title/$title_id"
mkdir -p "$build"

cc() { PS5_PAYLOAD_SDK="$sdk" sh "$vk/tooling/prospero-clang18" "$@"; }
cxx_flags=(-std=c++20 -O2 -fno-exceptions -fno-rtti -ffunction-sections -fdata-sections)
cc -std=c11 -O2 -Wall -Wextra -Werror -ffunction-sections -fdata-sections -c "$here/src/main.c" -o "$build/main.o"
cc "${cxx_flags[@]}" -c "$native/app_crt.cpp" -o "$build/app_crt.o"
cc "${cxx_flags[@]}" -c "$native/app_cpp_runtime.cpp" -o "$build/app_cpp_runtime.o"

# The system modules PS5_Vulkan's titles import beyond the SDK's stubs, as link-time stubs whose
# bodies are never packaged (its tools/build.sh, build_system_link_stub).
stubs=()
for pair in libSceAgc:agc_link_stub.c libSceAgcDriver:agc_driver_link_stub.c; do
    library="${pair%%:*}"
    cc -std=c11 -O2 -fPIC -c "$vk/vendor/ps5/sdk/stubs/${pair#*:}" -o "$build/$library.o"
    "$sdk/bin/prospero-lld" --shared -soname "$library.prx" -o "$build/$library.so" "$build/$library.o"
    stubs+=("$build/$library.so")
done

# The SDK fork's platform layer gives the title entry point its floating-point setup.
"$sdk/bin/prospero-lld" -T "$native/ps5-pie.ld" --eh-frame-hdr \
    --version-script "$native/app-symbols.map" --exclude-libs=ALL \
    -e _start -o "$build/launcher.elf" \
    "$build/app_crt.o" "$build/app_cpp_runtime.o" "$build/main.o" "${stubs[@]}" \
    --start-group "$sdk/target/lib/libps5platform.a" --end-group \
    --as-needed "$sdk"/target/lib/*.so

# lld only warns about a missing entry; a title entered at 0 traps at its first byte.
start="$("$sdk/bin/llvm-nm" "$build/launcher.elf" | awk '$3 == "_start" && $2 == "T" {print $1}')"
entry="$(readelf -h "$build/launcher.elf" | awk '/Entry point address/ {print $4}')"
[ -n "$start" ] && [ "$((16#$start))" -eq "$((entry))" ] && [ "$((entry))" -ne 0 ] \
    || fail "the entry point is $entry, not _start (${start:-undefined})"

stub_flags=()
for stub in "${stubs[@]}"; do stub_flags+=(--stub "$stub"); done
"$tool" link --in "$build/launcher.elf" --out "$build/eboot.elf" --stub-dir "$sdk/target/lib" \
    "${stub_flags[@]}" --module-sdk "$module_sdk" --companion-sdk "$companion_sdk" --file-name eboot.elf

rm -rf -- "$out"
mkdir -p "$out/sce_sys" "$out/sce_module"
"$tool" self --sign --in "$build/eboot.elf" --out "$out/eboot.bin" --magic "$fself_magic"
cp "$param" "$here/sce_sys/icon0.png" "$out/sce_sys/"
# The title's libc module, signed as PS5_Vulkan ships it, or signed here.
case "$(od -An -tx4 -N4 "$vk/runtime/libc.prx" | tr -d ' ')" in
    1d3d154f|eef51454) cp "$vk/runtime/libc.prx" "$out/sce_module/libc.prx" ;;
    *) "$tool" self --sign --in "$vk/runtime/libc.prx" --out "$out/sce_module/libc.prx" ;;
esac
printf '%s\n' "$out"
