#!/usr/bin/env bash
# rustc's linker for PS5 titles (title/build.sh names it). rustc hands over its objects, its
# rlibs and the archives its build scripts made; they are linked with PS5_Vulkan's title recipe
# (its SDK fork's start code `app_crt`, the system modules' stubs) and its RADV link recipe
# (tools/radv-link.sh: the platform layer bound to libc's names, its heap and thread stacks),
# and the result is converted and fake-signed into the eboot.bin written at rustc's -o path.
# The unsigned ELF, with symbols, stays beside it as <output>.elf.
#
# A crate whose build script passes the link argument --ps5-title-radv gets RADV itself, the
# archive $RADV_ARCHIVE names (default: PS5_Vulkan's radv-release), with Vulkan's entry point
# vk_icdGetInstanceProcAddr. One recipe for every title, so Rust and RADV's C share libc's
# FreeBSD 11 layouts (title/build.sh) and the platform's functions.
#
# $PS5_VULKAN names a set-up PS5_Vulkan checkout (default ~/ps5/PS5_Vulkan).
set -euo pipefail

vk="${PS5_VULKAN:-$HOME/ps5/PS5_Vulkan}"
sdk="$vk/.deps/native/ps5-payload-sdk"
native="$vk/tooling/native"
tool="$vk/build/host/ps5-native-tool"
# Loader and container constants of PS5_Vulkan's titles (its tools/build.sh).
module_sdk=0x02000009
companion_sdk=0x08050001
fself_magic=0x1D3D154F

fail() { printf 'title link: %s\n' "$*" >&2; exit 1; }
for file in "$sdk/bin/prospero-lld" "$vk/tooling/prospero-clang18" "$tool" "$native/app_crt.cpp" \
    "$native/ps5-pie.ld" "$native/app-symbols.map" "$sdk/target/lib/libps5platform.a" "$vk/tools/radv-link.sh"; do
    [ -e "$file" ] || fail "missing $file: set PS5_VULKAN to a set-up PS5_Vulkan checkout"
done

# rustc's command line, its @response files expanded (one argument a line).
args=()
for arg in "$@"; do
    if [[ $arg == @* && -f ${arg#@} ]]; then
        mapfile -t lines < "${arg#@}"
        args+=("${lines[@]}")
    else
        args+=("$arg")
    fi
done

output=""
radv=false
objects=()
archives=()
directories=()
libraries=()
for ((i = 0; i < ${#args[@]}; i++)); do
    arg=${args[i]}
    case $arg in
        -o) output=${args[++i]} ;;
        --ps5-title-radv) radv=true ;;
        -L) directories+=("${args[++i]}") ;;
        -L*) directories+=("${arg#-L}") ;;
        -l) libraries+=("${args[++i]}") ;;
        -l*) libraries+=("${arg#-l}") ;;
        *.o) objects+=("$arg") ;;
        *.rlib|*.a) archives+=("$arg") ;;
        *) ;; # flags for the payload driver: the title recipe brings its own
    esac
done
[ -n "$output" ] || fail "no -o in rustc's link command"

# A library a build script made is an archive in one of rustc's -L directories (a static
# `-l`); every other name is a system module, which the stubs below resolve.
for library in "${libraries[@]}"; do
    name=${library#static=}
    name=${name%%:*}
    for directory in "${directories[@]}"; do
        if [ -s "$directory/lib$name.a" ] && [ "$(stat -c %s "$directory/lib$name.a")" -gt 8 ]; then
            archives+=("$directory/lib$name.a")
            break
        fi
    done
done

work="$output.title"
mkdir -p "$work"
cc() { PS5_PAYLOAD_SDK="$sdk" sh "$vk/tooling/prospero-clang18" "$@"; }
cxx_flags=(-std=c++20 -O2 -fno-exceptions -fno-rtti -ffunction-sections -fdata-sections)
# Rebuilt when missing or stale, under a temporary name: an interrupted build once left WoWee
# an empty app_crt.o, which links without _start.
for unit in app_crt app_cpp_runtime; do
    if [ ! -s "$work/$unit.o" ] || [ "$native/$unit.cpp" -nt "$work/$unit.o" ]; then
        cc "${cxx_flags[@]}" -c "$native/$unit.cpp" -o "$work/$unit.o.tmp"
        mv "$work/$unit.o.tmp" "$work/$unit.o"
    fi
done
# The system modules PS5_Vulkan's titles import beyond the SDK's stubs, as link-time stubs
# whose bodies are never packaged: its RADV titles' wider ones (the AGC driver's submission
# calls RADV's winsys makes), the probe's narrow ones otherwise.
if $radv; then
    stub_sources=(libSceAgc:agc_canary_link_stub.c libSceAgcDriver:agc_driver_canary_link_stub.c)
    stub_dir="$work/stubs-radv"
else
    stub_sources=(libSceAgc:agc_link_stub.c libSceAgcDriver:agc_driver_link_stub.c)
    stub_dir="$work/stubs"
fi
mkdir -p "$stub_dir"
stubs=()
for pair in "${stub_sources[@]}"; do
    library="${pair%%:*}"
    if [ ! -s "$stub_dir/$library.so" ]; then
        cc -std=c11 -O2 -fPIC -c "$vk/vendor/ps5/sdk/stubs/${pair#*:}" -o "$stub_dir/$library.o"
        "$sdk/bin/prospero-lld" --shared -soname "$library.prx" -o "$stub_dir/$library.so" "$stub_dir/$library.o"
    fi
    stubs+=("$stub_dir/$library.so")
done

# PS5_Vulkan's RADV recipe: its linker script (which also names the unwind tables' bounds, as
# the SDK's libunwind finds them), the platform layer, libc++ and the builtins, and the flags
# that bind libc's names to the platform's functions. A title without RADV links the rest.
radv_archive="${RADV_ARCHIVE:-$vk/.deps/native/radv-release/lib/libvulkan_radeon.ps5.a}"
if $radv; then
    [ -s "$radv_archive" ] || fail "no RADV archive at $radv_archive: set RADV_ARCHIVE, or build PS5_Vulkan's (tools/build-radv.sh release)"
fi
# shellcheck source=/dev/null
source "$vk/tools/radv-link.sh"
radv_link_recipe "$vk" "$sdk" "$( $radv && echo "$radv_archive" || echo "$sdk/target/lib/libps5platform.a" )" \
    || fail "PS5_Vulkan's RADV recipe is missing an input"
inputs=()
for ((i = 0; i < ${#radv_link_inputs[@]}; i++)); do
    if [ "${radv_link_inputs[i]}" = --whole-archive ] && ! $radv; then
        i=$((i + 2)) # the archive and --no-whole-archive
        continue
    fi
    inputs+=("${radv_link_inputs[i]}")
    # Rust's archives in the recipe's group, with the platform layer they call and that calls
    # them back (ps5-title-rt's forwarders).
    [ "${radv_link_inputs[i]}" = --start-group ] && inputs+=("${archives[@]}")
done
# ps5-title-rt's own, which the recipe would bind to the platform's: getaddrinfo asks the
# console's resolver (the platform's reads numbers alone), readlink, symlink and link answer
# that /data holds no links, mkstemp is the platform's mkstemps, futimens sets times by the
# descriptor's path (the platform's calls futimes, which a title may not), and
# __cxa_thread_atexit_impl keeps thread_local destructors with the emulated thread-local objects
# they destroy (ps5-title-rt's tls, whose __emutls_get_address the Rust archives, first in the
# recipe's group, give before Clang's builtins do).
flags=()
for flag in "${radv_link_flags[@]}"; do
    name=${flag#--defsym=}
    name=${name%%=*}
    case $flag in --defsym=*) case " getaddrinfo freeaddrinfo readlink symlink link mkstemp futimens __cxa_thread_atexit_impl " in *" $name "*) continue ;; esac ;; esac
    flags+=("$flag")
done
# libc's FreeBSD 11 layouts name the calls whose layouts FreeBSD 12 changed by their old
# versions, which the system modules' stubs have no versions to match: each is bound to the
# FreeBSD 11 call it names, the platform's or libkernel's (through ps5-title-rt's forwarders).
for pair in stat@FBSD_1.0=ps5_title_stat lstat@FBSD_1.0=ps5_title_lstat fstat@FBSD_1.0=ps5_title_fstat \
        kevent@FBSD_1.0=ps5_title_kevent fstatat@FBSD_1.1=ps5_fstatat readdir@FBSD_1.0=ps5_readdir \
        readdir_r@FBSD_1.0=readdir_r statfs@FBSD_1.0=ps5_title_statfs fstatfs@FBSD_1.0=ps5_title_fstatfs \
        getmntinfo@FBSD_1.0=ps5_title_getmntinfo mknodat@FBSD_1.1=ps5_title_mknodat; do
    flags+=("--defsym=$pair")
done
# ps5-title-rt's around a title's refusals: descriptor flags and copies, socket flags, and the
# descriptors' paths futimens needs.
flags+=(--wrap=fcntl --wrap=socket --wrap=close --wrap=open)
# A title may not exit (SIGSYS): ps5-title-rt's exit and _exit log the code and stay idle.
flags+=(--wrap=exit --wrap=_exit)
# A title's standard output and error reach no terminal: ps5-title-rt's write copies them to the
# kernel log.
flags+=(--wrap=write)
# Thread stacks in direct memory: ps5-title-rt's __wrap_pthread_create, __wrap_pthread_join and
# __wrap_pthread_detach take the platform layer's place under the RADV recipe's --wrap, and its
# guard-size answer lets std start threads on them.
flags+=(--wrap=pthread_attr_getguardsize)
# The title heap is ps5-title-rt's (its heap.rs, over the platform's dlmalloc): the Rust archives,
# first in the recipe's group, give every function of the platform's heap.o, which is then never
# taken. Its segments come from the top of the direct memory pool, RADV's from the bottom.
# Weak references to optional calls no module exports, which the title converter refuses as
# imports: null, which each caller tests for. std's to calls FreeBSD added after 11 (spawning in
# a directory); aws-lc's to a program's own allocator hooks; jemalloc's sized free; and the C++
# thread-local initializer of the chat templates' cache (`_ZTH`, defined only where one is needed).
{ printf '{\n    local:\n'; for name in posix_spawn_file_actions_addchdir posix_spawn_file_actions_addchdir_np \
        OPENSSL_memory_alloc OPENSSL_memory_free OPENSSL_memory_get_size OPENSSL_memory_realloc sdallocx \
        _ZTHN16templates_native7rendersE; do
    flags+=("--defsym=$name=0"); printf '        %s;\n' "$name"; done; printf '};\n'; } > "$work/null-local.map"
flags+=(--version-script "$work/null-local.map")
# lstat is refused to a title (EPERM): every caller's, C's included (the platform's fstatat with
# AT_SYMLINK_NOFOLLOW), goes to ps5-title-rt's, which answers with stat.
flags+=(--defsym=lstat=ps5_title_lstat)
printf '{\n    local:\n        lstat;\n};\n' > "$work/bound-local.map"
flags+=(--version-script "$work/bound-local.map")
# As PS5_Vulkan's RADV title has them: RADV's weak dispatch entry points nothing defines become
# absolute 0, as the code tests for, rather than imports no module exports.
if $radv; then
    weak_inputs=("$work/app_crt.o" "$work/app_cpp_runtime.o" "${objects[@]}" "${archives[@]}" "${stubs[@]}" "$sdk"/target/lib/*.so)
    for input in "${inputs[@]}"; do [ -f "$input" ] && weak_inputs+=("$input"); done
    mapfile -t weak_null < <(bash "${WEAK_NULL_TOOL:-/mnt/c/WoWeePS5/ps5/tools/weak_null_defsyms.sh}" \
        "$sdk/bin/llvm-nm" "${weak_inputs[@]}")
    { printf '{\n    local:\n'; for d in "${weak_null[@]}"; do d=${d#--defsym=}; printf '        %s;\n' "${d%%=*}"; done; printf '};\n'; } \
        > "$work/weak-null-local.map"
    flags+=("${weak_null[@]}" --version-script "$work/weak-null-local.map")
    printf 'title link: RADV from %s; weak references set to null: %s\n' "$radv_archive" "${#weak_null[@]}" >&2
else
    # RADV's link keeps every section, as PS5_Vulkan's does; without it, unused ones go.
    flags+=(--gc-sections)
fi

# --no-dependent-libraries: the SDK's libunwind.a asks for libpthread, which the system
# modules' stubs below provide.
"$sdk/bin/prospero-lld" "${radv_linker_script[@]}" --eh-frame-hdr --no-dependent-libraries --error-limit=0 "${flags[@]}" \
    --version-script "$native/app-symbols.map" --exclude-libs=ALL \
    -e _start -o "$output.elf" \
    "$work/app_crt.o" "$work/app_cpp_runtime.o" "${objects[@]}" \
    "${inputs[@]}" \
    "${stubs[@]}" --as-needed "$sdk"/target/lib/*.so

# lld only warns about a missing entry; a title entered at 0 traps at its first byte.
start="$("$sdk/bin/llvm-nm" "$output.elf" | awk '$3 == "_start" && $2 == "T" {print $1}')"
entry="$(readelf -h "$output.elf" | awk '/Entry point address/ {print $4}')"
[ -n "$start" ] && [ "$((16#$start))" -eq "$((entry))" ] && [ "$((entry))" -ne 0 ] \
    || fail "the entry point is $entry, not _start (${start:-undefined})"

stub_flags=()
for stub in "${stubs[@]}"; do stub_flags+=(--stub "$stub"); done
"$tool" link --in "$output.elf" --out "$work/eboot.elf" --stub-dir "$sdk/target/lib" \
    "${stub_flags[@]}" --module-sdk "$module_sdk" --companion-sdk "$companion_sdk" --file-name eboot.elf >&2
"$tool" self --sign --in "$work/eboot.elf" --out "$output" --magic "$fself_magic" >&2
