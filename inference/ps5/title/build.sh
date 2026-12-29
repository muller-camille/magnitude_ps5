#!/usr/bin/env bash
# Builds a binary of the PS5 workspace as a title: inference/target/ps5/title/<titleId>/, a
# folder ShadowMountPlus puts on the home screen (deploy.sh sends it).
#
#   inference/ps5/title/build.sh <package> <sce_sys folder> [cargo build arguments...]
#
# The sce_sys folder holds the title's param.json (its titleId names the output) and icon0.png.
# Rust is built as for a payload (the x86_64-sie-freebsd target, -Zbuild-std), then linked by
# link.sh with PS5_Vulkan's title and RADV recipes; ps5-std-rt leaves libc to the title
# (PS5_STD_RT_TITLE).
# $PS5_VULKAN names the set-up PS5_Vulkan checkout (default ~/ps5/PS5_Vulkan).
set -euo pipefail

here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ps5="$(cd -- "$here/.." && pwd)"
inference="$(cd -- "$ps5/.." && pwd)"
package="${1:?usage: title/build.sh <package> <sce_sys folder> [cargo arguments...]}"
sce_sys="$(cd -- "${2:?usage: title/build.sh <package> <sce_sys folder>}" && pwd)"
shift 2
vk="${PS5_VULKAN:-$HOME/ps5/PS5_Vulkan}"
export PS5_VULKAN="$vk"
sdk="$vk/.deps/native/ps5-payload-sdk"

fail() { printf 'title build: %s\n' "$*" >&2; exit 1; }
[ -f "$sce_sys/param.json" ] && [ -f "$sce_sys/icon0.png" ] || fail "$sce_sys needs param.json and icon0.png"
[ -f "$vk/runtime/libc.prx" ] || fail "no $vk/runtime/libc.prx: set up PS5_Vulkan (its README)"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

export RUSTC_BOOTSTRAP=1
# Apart from the payload build's: a title's std links differently (PS5_STD_RT_TITLE).
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/magnitude-ps5-title/target}"
mkdir -p "$CARGO_TARGET_DIR"
export PS5_STD_RT_TITLE=1
export CARGO_TARGET_X86_64_SIE_FREEBSD_LINKER="$here/link.sh"
# RADV as PS5_Vulkan's release build has it, with this repository's patches (patches/radv-*.patch,
# title/radv-patched.sh), unless RADV_ARCHIVE names another.
if [ -z "${RADV_ARCHIVE:-}" ]; then
    RADV_ARCHIVE="$(bash "$here/radv-patched.sh")" || fail "no patched RADV archive"
fi
export RADV_ARCHIVE
# C and C++ dependencies build against the title SDK's headers, with its compilers.
export CC_x86_64_sie_freebsd="$here/cc.sh"
export CXX_x86_64_sie_freebsd="$here/cc.sh"
export AR_x86_64_sie_freebsd="$sdk/bin/llvm-ar"
# cc-rs passes the target's LLVM triple (x86_64-unknown-freebsd), which overrides the one the
# compiler wrapper sets and with it the SDK's headers: the SDK's own, given after it, wins.
export CFLAGS_x86_64_sie_freebsd="--target=x86_64-sie-ps5"
# C++ with exceptions and RTTI, as the payload SDK's prospero-clang++ compiles it (the PS5
# target's default is neither): the engine's chat templates (llama.cpp's) throw and use typeid.
export CXXFLAGS_x86_64_sie_freebsd="--target=x86_64-sie-ps5 -frtti -fexceptions"
# aws-lc (rustls's crypto) seeds from getentropy, which the SDK's headers do not declare: it gets
# the declaration here (as for a payload), and ps5-title-rt the definition.
export AWS_LC_SYS_CFLAGS_x86_64_sie_freebsd="--target=x86_64-sie-ps5 -include $ps5/include/getentropy.h"
export PS5_PAYLOAD_SDK="$sdk"
# ps5_title: crates link ps5-title-rt rather than ps5-std-rt.
# libc in FreeBSD 11's layouts (stat, dirent, kevent), as the system modules and the SDK's C
# have them: std's copy (libc 0.2.175) reads the variable, crates.io's newer one the cfg.
# link.sh binds the old versions' names those layouts call.
export RUST_LIBC_UNSTABLE_FREEBSD_VERSION=11
export CARGO_TARGET_X86_64_SIE_FREEBSD_RUSTFLAGS="--cfg mio_unsupported_force_waker_pipe --cfg ps5_title --cfg libc_unstable_freebsd_version=\"11\""

cargo build \
    --manifest-path "$ps5/Cargo.toml" \
    --target "$ps5/x86_64-sie-freebsd.json" \
    -Zbuild-std=std,panic_abort \
    --release \
    --package "$package" \
    --message-format=json-render-diagnostics \
    "$@" \
    > "$CARGO_TARGET_DIR/$package.title.json"

binary="$(sed -n 's/.*"reason":"compiler-artifact".*"executable":"\([^"]*\)".*/\1/p' "$CARGO_TARGET_DIR/$package.title.json" | head -1)"
[ -n "$binary" ] || fail "cargo built no executable for $package"
title_id="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["titleId"])' "$sce_sys/param.json")"
out="$inference/target/ps5/title/$title_id"
rm -rf -- "$out"
mkdir -p "$out/sce_sys" "$out/sce_module"
cp "$binary" "$out/eboot.bin"
cp "$sce_sys/param.json" "$sce_sys/icon0.png" "$out/sce_sys/"
cp "$vk/runtime/libc.prx" "$out/sce_module/libc.prx"
printf '%s\n%s (unsigned, with symbols: %s.elf)\n' "$out" "$binary" "$binary"
