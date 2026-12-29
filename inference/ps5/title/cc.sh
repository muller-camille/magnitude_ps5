#!/bin/sh
# The C and C++ compiler of title builds (title/build.sh names it for cc-rs): PS5_Vulkan's
# wrapper, which its checkout keeps without the executable bit.
exec sh "${PS5_VULKAN:?title/build.sh sets PS5_VULKAN}/tooling/prospero-clang18" "$@"
