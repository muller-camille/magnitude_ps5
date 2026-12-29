#!/usr/bin/env bash
# Builds a binary of the PS5 workspace as a payload ELF.
#
#   inference/ps5/build.sh [package] [cargo build arguments...]
#
# The package defaults to magnitude-ps5-probe. The stripped ELF goes to
# inference/target/ps5/<binary>.elf; send it with send.sh.
set -euo pipefail

here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
inference="$(cd -- "$here/.." && pwd)"
# FreeBSD's ABI on Sony's console. Not `x86_64-sie-ps5`, the SDK clang's name:
# crates that parse the target as a triple (target-lexicon, for Cranelift's host)
# know no `ps5` operating system.
target=x86_64-sie-freebsd
package="${1:-magnitude-ps5-probe}"
[ "$#" -eq 0 ] || shift

fail() { printf 'build: %s\n' "$*" >&2; exit 1; }

sdk="${PS5_PAYLOAD_SDK:-$HOME/.local/share/ps5-payload-sdk}"
[ -x "$sdk/bin/prospero-clang" ] || fail "no PS5 payload SDK at $sdk; run inference/ps5/setup.sh"
export PS5_PAYLOAD_SDK="$sdk"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

# -Zbuild-std and a JSON target need unstable flags on the toolchain
# inference/rust-toolchain.toml pins.
export RUSTC_BOOTSTRAP=1
# Build output stays on the Linux filesystem: on a WSL /mnt/c checkout it would be
# slow, and build scripts there cannot chmod what they write.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/magnitude-ps5/target}"
mkdir -p "$CARGO_TARGET_DIR"

# The SDK's compilers build every C and C++ dependency for the console; cc-rs reads these.
export CC_x86_64_sie_freebsd="$sdk/bin/prospero-clang"
export CXX_x86_64_sie_freebsd="$sdk/bin/prospero-clang++"
export AR_x86_64_sie_freebsd="$sdk/bin/prospero-ar"
# cc-rs passes the target's LLVM triple (x86_64-unknown-freebsd), which overrides the one the
# SDK's compilers set and with it the SDK's C headers: the SDK's own triple, given after it, wins.
export CFLAGS_x86_64_sie_freebsd="--target=x86_64-sie-ps5"
export CXXFLAGS_x86_64_sie_freebsd="--target=x86_64-sie-ps5"
# aws-lc (rustls's crypto) seeds from getentropy, which FreeBSD 11's libc lacks: it gets the
# declaration here, and magnitude-ps5-server the definition. These flags replace the ones above
# for aws-lc alone.
export AWS_LC_SYS_CFLAGS_x86_64_sie_freebsd="--target=x86_64-sie-ps5 -include $here/include/getentropy.h"
export CARGO_TARGET_X86_64_SIE_FREEBSD_LINKER="$sdk/bin/prospero-clang"
# mio wakes tokio through a pipe: the waker ps5-rust tested on the console.
export CARGO_TARGET_X86_64_SIE_FREEBSD_RUSTFLAGS="--cfg mio_unsupported_force_waker_pipe"

cargo build \
    --manifest-path "$here/Cargo.toml" \
    --target "$here/$target.json" \
    -Zbuild-std=std,panic_abort \
    --release \
    --package "$package" \
    --message-format=json-render-diagnostics \
    "$@" \
    > "$CARGO_TARGET_DIR/$package.build.json"

# The binaries the build produced, from cargo's own report.
mkdir -p "$inference/target/ps5"
binaries="$(sed -n 's/.*"reason":"compiler-artifact".*"executable":"\([^"]*\)".*/\1/p' "$CARGO_TARGET_DIR/$package.build.json")"
[ -n "$binaries" ] || fail "cargo built no executable for $package"
for binary in $binaries; do
    elf="$inference/target/ps5/$(basename "$binary").elf"
    "$sdk/bin/prospero-strip" -o "$elf" "$binary"
    printf '%s\n' "$elf"
done
