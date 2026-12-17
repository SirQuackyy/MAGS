#!/bin/bash
# Local development only. Never change the login keychain or its access list.
set -euo pipefail
app="${1:?staged .app required}"
installed="${2:-/Applications/MAGS.app}"
[[ -d "$app" && ! -L "$app" && "$app" != "$installed" ]]
[[ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" == dev.gamedev-studio.app ]]
identity="${MAGS_LOCAL_SIGN_IDENTITY:-}"
if [[ -z "$identity" && "${CI:-}" != true ]]; then
  candidates="$(/usr/bin/security find-identity -v -p codesigning | awk '/"Apple Development:/ {print $2}')"
  if [[ "$candidates" =~ ^[A-F0-9]{40}$ ]]; then identity="$candidates"; fi
fi
requirement=""
if [[ -d "$installed" && "${CI:-}" != true ]]; then
  [[ ! -L "$installed" ]]
  /usr/bin/codesign --verify --strict --deep "$installed"
  requirement="$(/usr/bin/codesign --display -r- "$installed" 2>&1 | sed -n 's/^designated => //p')"
  [[ -n "$requirement" ]]
  # An ad-hoc build only matches its old executable. Its first migration to
  # signed development builds requires a normal macOS authorization.
  if [[ "$requirement" == cdhash* ]]; then requirement=""; fi
fi
if [[ -n "$identity" ]]; then
  /usr/bin/codesign --force --sign "$identity" --identifier dev.gamedev-studio.app "$app"
elif [[ -n "$requirement" ]]; then
  echo "Cannot select a unique Apple development identity. Existing installation preserved." >&2
  exit 1
fi
/usr/bin/codesign --verify --strict --deep "$app"
if [[ -n "$requirement" ]]; then
  /usr/bin/codesign --verify --strict --deep -R "=$requirement" "$app" ||
    { echo "Staged app does not match the existing Keychain identity." >&2; exit 1; }
fi
