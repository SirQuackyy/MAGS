#!/bin/bash
# Package the Linux build as gamedev-studio-linux-x64.tar.gz: the two binaries, a .desktop
# entry, install.sh (= tools/install-linux.sh, installs the prebuilt binaries) and the docs.
#   tools/linux/package.sh <dir with gamedev-studio + gamedev-studio-mcp> <output dir>
# The top folder is gamedev-studio-linux-x64/ (the in-app updater expects that layout).
set -euo pipefail
BIN="${1:?bin dir}"
OUT="${2:?output dir}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
NAME=gamedev-studio-linux-x64
STAGE="$OUT/$NAME"
# Reject stale build outputs or a half-staged adapter before changing the archive.
python3 "$ROOT/tools/portable/companion.py" verify "$BIN" --offline
rm -rf "$STAGE"
mkdir -p "$STAGE"
if [[ -d "$BIN/semantic" ]]; then cp -R "$BIN/semantic" "$STAGE/"; fi
install -m 0755 "$BIN/gamedev-studio" "$BIN/gamedev-studio-mcp" "$STAGE/"
install -m 0644 "$ROOT/tools/linux/gamedev-studio.desktop" "$ROOT/README.md" "$ROOT/LICENSE" "$ROOT/NOTICE" "$ROOT/docs/SETUP.md" "$STAGE/"
install -m 0755 "$ROOT/tools/install-linux.sh" "$STAGE/install.sh"
if [[ -e "$BIN/AccountSync" || -e "$BIN/mags-node" ]]; then
    test -x "$BIN/mags-node"
    test -f "$BIN/AccountSync/manifest.json"
    test -f "$BIN/AccountSync/clients/account-companion.mjs"
    install -m 0755 "$BIN/mags-node" "$STAGE/"
    cp -R "$BIN/AccountSync" "$STAGE/"
fi
# Exercise the shipped binaries in a temporary profile. GPUI headless drives
# layout and paint without requiring an X server or GPU on the Linux runner.
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
    python3 "$ROOT/tools/macos/check_tools.py" "$STAGE/gamedev-studio-mcp"
    python3 "$ROOT/tools/macos/check_ui.py" "$STAGE/gamedev-studio"
fi
tar -C "$OUT" --owner=0 --group=0 --numeric-owner -czf "$OUT/$NAME.tar.gz" "$NAME"
echo "$OUT/$NAME.tar.gz"
