#!/usr/bin/env bash
# Validate packaged binaries in place. Never substitute a developer build.
set -euo pipefail
dir="$(cd "$1" && pwd)"
names=(gamedev-studio gamedev-studio-mcp)
if [[ -e "$dir/mags-node" ]]; then names+=(mags-node); fi
for name in "${names[@]}"; do
    binary="$dir/$name"
    test -x "$binary"
    required=$(readelf --version-info --wide "$binary" | grep -Eo 'GLIBC_[0-9]+(\.[0-9]+)+' | sort -Vu | tail -n 1)
    echo "$name requires $required"
    if [[ "$(printf '%s\n' "$required" GLIBC_2.39 | sort -V | tail -n 1)" != GLIBC_2.39 ]]; then
        echo "Linux packages must run on the glibc 2.39 baseline" >&2
        exit 1
    fi
done
python3 tools/macos/check_tools.py "$dir/gamedev-studio-mcp"
python3 tools/macos/check_ui.py "$dir/gamedev-studio"
