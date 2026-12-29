#!/usr/bin/env bash
# Sets up the PS5 build toolchain on x86-64 Linux or WSL. Safe to run again.
#
#   inference/ps5/setup.sh
#
# 1. Checks the host tools the SDK and the C/C++ crates need; prints the apt command
#    for any that are missing (this script never runs sudo).
# 2. Installs the Rust toolchain inference/rust-toolchain.toml pins, with rust-src
#    for -Zbuild-std.
# 3. Downloads the PS5 payload SDK release below into $PS5_PAYLOAD_SDK
#    (default ~/.local/share/ps5-payload-sdk), checked against its published SHA-256.
# 4. Puts ps5-std-rt, at the rev inference/ps5/Cargo.toml pins and with
#    patches/ps5-std-rt.patch applied, in inference/ps5/vendor/ps5-std-rt (not
#    versioned), where that Cargo.toml's [patch] takes it from.
set -euo pipefail

sdk_version=v0.50
sdk_sha256=2993a69e52fea04a32bf1753318fc60b3f918ab635bdf946870e7d1849557bb2
sdk_url="https://github.com/ps5-payload-dev/sdk/releases/download/$sdk_version/ps5-payload-sdk.zip"
sdk_dir="${PS5_PAYLOAD_SDK:-$HOME/.local/share/ps5-payload-sdk}"

here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
inference="$(cd -- "$here/.." && pwd)"

say() { printf '%s\n' "$*" >&2; }
fail() { say "setup: $*"; exit 1; }

[ "$(uname -s)" = Linux ] && [ "$(uname -m)" = x86_64 ] || fail "run this on x86-64 Linux or WSL"

# 1. Host tools. The SDK drives the host clang/lld through llvm-config (18 to 21);
#    bindgen needs libclang; cmake and ninja build the C/C++ crates.
missing=()
for tool in clang ld.lld llvm-objcopy llvm-ar cmake ninja pkg-config socat unzip curl git python3 sha256sum; do
    command -v "$tool" >/dev/null 2>&1 || missing+=("$tool")
done
libclang=no
for candidate in /usr/lib/llvm-*/lib/libclang.so* /usr/lib/x86_64-linux-gnu/libclang*.so* /usr/lib64/libclang.so*; do
    if [ -e "$candidate" ]; then libclang=yes; break; fi
done
[ "$libclang" = yes ] || missing+=(libclang)
if [ "${#missing[@]}" -gt 0 ]; then
    say "setup: missing host tools: ${missing[*]}"
    say "Install them (Debian/Ubuntu), then run this script again:"
    say "  sudo apt-get update && sudo apt-get install -y clang lld llvm libclang-dev cmake ninja-build pkg-config socat unzip curl git python3"
    exit 1
fi

# 2. Rust. rustup reads the pin from inference/rust-toolchain.toml.
if ! command -v rustup >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/rustup" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v rustup >/dev/null 2>&1; then
    say "Installing rustup for this user (no sudo), from https://sh.rustup.rs"
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --default-toolchain none --profile minimal --no-modify-path
    export PATH="$HOME/.cargo/bin:$PATH"
fi
# A Windows checkout may carry CRLF line endings.
toolchain="$(tr -d '\r' < "$inference/rust-toolchain.toml" | sed -n 's/^channel *= *"\(.*\)"/\1/p')"
[ -n "$toolchain" ] || fail "no channel in $inference/rust-toolchain.toml"
rustup toolchain install "$toolchain" --profile minimal --component rust-src --no-self-update
say "Rust: $(rustup run "$toolchain" rustc --version)"

# 3. The PS5 payload SDK.
if [ -x "$sdk_dir/bin/prospero-clang" ] && [ "$(cat "$sdk_dir/.magnitude-sdk-version" 2>/dev/null)" = "$sdk_version" ]; then
    say "SDK: $sdk_version already in $sdk_dir"
else
    scratch="$(mktemp -d)"
    trap 'rm -rf "$scratch"' EXIT
    say "Downloading PS5 payload SDK $sdk_version"
    curl --fail --location --proto '=https' --silent --show-error --output "$scratch/sdk.zip" "$sdk_url"
    echo "$sdk_sha256  $scratch/sdk.zip" | sha256sum --check --status \
        || fail "the SDK download does not match its published SHA-256"
    unzip -q "$scratch/sdk.zip" -d "$scratch/unpacked"
    clang_path="$(find "$scratch/unpacked" -path '*/bin/prospero-clang' -type f -print -quit)"
    [ -n "$clang_path" ] || fail "the SDK archive has no bin/prospero-clang"
    sdk_root="$(dirname "$(dirname "$clang_path")")"
    rm -rf "$sdk_dir"
    mkdir -p "$(dirname "$sdk_dir")"
    mv "$sdk_root" "$sdk_dir"
    printf '%s\n' "$sdk_version" > "$sdk_dir/.magnitude-sdk-version"
    say "SDK: $sdk_version installed in $sdk_dir"
fi
"$sdk_dir/bin/prospero-clang" --version >/dev/null || fail "prospero-clang does not run; check that llvm-config 18 to 21 is installed"

# 4. ps5-std-rt, patched. The stamp names the rev and the patch it was made from, so
#    a change to either makes it again.
rt_url=https://github.com/neokuze/ps5-rust
rt_rev="$(tr -d '\r' < "$here/Cargo.toml" | sed -n 's/^ps5-std-rt = { git = "[^"]*", rev = "\([0-9a-f]*\)" }$/\1/p')"
[ -n "$rt_rev" ] || fail "no ps5-std-rt rev in $here/Cargo.toml"
rt_patch="$here/patches/ps5-std-rt.patch"
rt_dir="$here/vendor/ps5-std-rt"
rt_stamp="$rt_rev $(tr -d '\r' < "$rt_patch" | sha256sum | cut -d' ' -f1)"
if [ "$(cat "$rt_dir/.magnitude-source" 2>/dev/null)" = "$rt_stamp" ]; then
    say "ps5-std-rt: $rt_rev, patched, already in $rt_dir"
else
    checkout="$(mktemp -d)"
    say "Fetching ps5-std-rt $rt_rev"
    git -C "$checkout" init -q
    git -C "$checkout" fetch -q --depth 1 "$rt_url" "$rt_rev"
    git -C "$checkout" checkout -q FETCH_HEAD
    tr -d '\r' < "$rt_patch" | git -C "$checkout" apply --directory=crates/ps5-std-rt \
        || fail "patches/ps5-std-rt.patch does not apply to ps5-std-rt $rt_rev"
    rm -rf "$rt_dir"
    mkdir -p "$(dirname "$rt_dir")"
    cp -R "$checkout/crates/ps5-std-rt" "$rt_dir"
    rm -rf "$checkout"
    printf '%s\n' "$rt_stamp" > "$rt_dir/.magnitude-source"
    say "ps5-std-rt: $rt_rev, patched, in $rt_dir"
fi

say ""
say "Ready. The PS5 build scripts read PS5_PAYLOAD_SDK; it defaults to $sdk_dir."
