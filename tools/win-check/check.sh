#!/usr/bin/env bash
# Type-check the whole workspace for x86_64-pc-windows-msvc from a Linux/macOS
# host. C dependencies (sqlite, libgit2, tree-sitter, ufbx, libdeflate) and the
# gpui resource manifest are "compiled" by a stub that only creates the output
# files — fine for `cargo check` (nothing is linked). Real builds: use Windows.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
stub="$(mktemp -d)"
for n in clang-cl llvm-lib llvm-rc lld-link; do ln -sf "$here/fake_msvc_tool.py" "$stub/$n"; done
chmod +x "$here/fake_msvc_tool.py"
export PATH="$stub:$PATH"
export CC_x86_64_pc_windows_msvc="$stub/clang-cl" CXX_x86_64_pc_windows_msvc="$stub/clang-cl" AR_x86_64_pc_windows_msvc="$stub/llvm-lib"
cd "$here/../.."
exec cargo check --workspace --target x86_64-pc-windows-msvc "$@"
