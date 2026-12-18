#!/usr/bin/env bash
# Windows Rust type-check only. C dependencies (including ring and libgit2)
# and GPUI resources use stub tools. A native Windows build and tests are
# still required. Never allow a stub object to enter a real Cargo target.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
scratch="$(mktemp -d "${TMPDIR:-/tmp}/mags-win-check.XXXXXXXX")"
trap 'rm -rf -- "$scratch"' EXIT
scratch="$(cd "$scratch" && pwd -P)"
mkdir "$scratch/bin"
for name in clang-cl llvm-lib llvm-rc lld-link; do
    cp "$here/fake_msvc_tool.py" "$scratch/bin/$name"
    chmod 700 "$scratch/bin/$name"
done
export PATH="$scratch/bin:$PATH"
export CC_x86_64_pc_windows_msvc="$scratch/bin/clang-cl"
export CXX_x86_64_pc_windows_msvc="$scratch/bin/clang-cl"
export AR_x86_64_pc_windows_msvc="$scratch/bin/llvm-lib"
export CARGO_TARGET_DIR="$scratch/target" CARGO_BUILD_BUILD_DIR="$scratch/build"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cd "$here/../.."
# Limit the scope with -p when only a subset of dependencies is available.
scope=workspace
for arg in "$@"; do
    case "$arg" in -p|-p?*|--package|--package=*) scope=package ;; esac
done
if [[ "$scope" == workspace ]]; then set -- --workspace "$@"; fi
cargo check --locked --all-targets --target x86_64-pc-windows-msvc \
    --target-dir "$CARGO_TARGET_DIR" --config "profile.dev.package.'*'.opt-level=0" "$@"
