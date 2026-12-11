#!/bin/bash
# Developer ID signing for release CI (replaces bundle.sh's ad-hoc signature).
#   MACOS_CERT_P12_BASE64=… MACOS_CERT_PASSWORD=… tools/macos/sign.sh "<path>/GameDev Agent Studio.app"
# Imports the .p12 into a throw-away keychain (path written to $RUNNER_TEMP/gds-keychain for
# cleanup), signs gamedev-studio-mcp, gamedev-studio and the bundle with the hardened runtime
# and a secure timestamp (both required for notarization). Secrets are never printed.
set -euo pipefail
APP="${1:?path to .app}"
: "${MACOS_CERT_P12_BASE64:?MACOS_CERT_P12_BASE64 is not set}"
: "${MACOS_CERT_PASSWORD:?MACOS_CERT_PASSWORD is not set}"
TMP="${RUNNER_TEMP:-$(mktemp -d)}"
KEYCHAIN="$TMP/gds-signing.keychain-db"
P12="$TMP/gds-signing.p12"
KC_PASS="$(uuidgen)"
trap 'rm -f "$P12"' EXIT

printf '%s' "$MACOS_CERT_P12_BASE64" | base64 --decode > "$P12"
security create-keychain -p "$KC_PASS" "$KEYCHAIN"
printf '%s\n' "$KEYCHAIN" > "$TMP/gds-keychain"
security set-keychain-settings -lut 21600 "$KEYCHAIN"
security unlock-keychain -p "$KC_PASS" "$KEYCHAIN"
security import "$P12" -k "$KEYCHAIN" -f pkcs12 -P "$MACOS_CERT_PASSWORD" -T /usr/bin/codesign >/dev/null
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KC_PASS" "$KEYCHAIN" >/dev/null
# search the temp keychain first, keep the existing ones (login, System) after it
existing=()
while IFS= read -r kc; do
  kc="${kc#"${kc%%[![:space:]]*}"}"
  kc="${kc%\"}"
  existing+=("${kc#\"}")
done < <(security list-keychains -d user)
security list-keychains -d user -s "$KEYCHAIN" "${existing[@]}"

IDENTITY="$(security find-identity -v -p codesigning "$KEYCHAIN" | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)"
if [ -z "$IDENTITY" ]; then
  echo "::error::MACOS_CERT_P12_BASE64 holds no valid 'Developer ID Application' identity"
  exit 1
fi
echo "Signing identity: $IDENTITY"

sign() { codesign --force --options runtime --timestamp --keychain "$KEYCHAIN" --sign "$IDENTITY" "$@"; }
# inside-out: helper binary, main binary, then the bundle (seals Info.plist + resources)
sign "$APP/Contents/MacOS/gamedev-studio-mcp"
sign --entitlements "$(dirname "$0")/entitlements.plist" "$APP/Contents/MacOS/gamedev-studio"
sign --entitlements "$(dirname "$0")/entitlements.plist" "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"
codesign -dv --verbose=2 "$APP" 2>&1 | grep -E '^(Authority|TeamIdentifier|Timestamp|Runtime)' || true
