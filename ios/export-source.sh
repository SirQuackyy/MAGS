#!/bin/bash
# Export only tracked Companion sources and their desktop build inputs.
set -euo pipefail
if [[ $# != 1 || -z "$1" || -e "$1" || -L "$1" ]]; then
    echo 'Supply one new output zip path.' >&2
    exit 2
fi
repo="$(cd "$(dirname "$0")/.." && pwd)"
map=crates/gamedev-studio/src/app/editor/tool-map.tsv
tmp="$(mktemp -d "$(dirname "$1")/.mags-source.XXXXXXXX")"
trap 'rm -f "$tmp/source.zip"; rmdir "$tmp"' EXIT
git -C "$repo" archive --format=zip --prefix=MAGS-iOS/ HEAD \
    ios crates/studio-core/src/levelgen "$map" rust-toolchain.toml LICENSE NOTICE \
    docs/editor/phone-parity.md docs/cloud-sync.md > "$tmp/source.zip"
unzip -tq "$tmp/source.zip" >/dev/null
for file in "$map" ios/MAGSCompanion.xcodeproj/project.pbxproj ios/Engine/Cargo.lock crates/studio-core/src/levelgen/mod.rs; do
    unzip -p "$tmp/source.zip" "MAGS-iOS/$file" | cmp - <(git -C "$repo" show "HEAD:$file")
done
ln "$tmp/source.zip" "$1"
git -C "$repo" rev-parse HEAD
