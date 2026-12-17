#!/usr/bin/env bash
# Public release input. Its independent manifest pin is already in the job
# environment and must also be visible to rustc when compiling the desktop.
set -euo pipefail
[[ "$MAGS_COMPANION_DIGEST" =~ ^[a-f0-9]{64}$ ]] || { echo "Missing portable manifest pin" >&2; exit 1; }
[[ "$MAGS_COMPANION_URL" == https://* ]] || { echo "Expected a pinned Companion HTTPS archive" >&2; exit 1; }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl --proto '=https' --proto-redir '=https' --fail --silent --show-error \
    --location --max-redirs 3 --max-filesize 335544320 --retry 2 --max-time 180 \
    --output "$tmp/adapter.zip" -- "$MAGS_COMPANION_URL"
python tools/portable/companion.py stage target/release --archive "$tmp/adapter.zip"
