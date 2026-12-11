#!/bin/bash
# Notarize + staple a Developer ID-signed app (release CI).
#   APPLE_ID=… APPLE_TEAM_ID=… APPLE_APP_PASSWORD=… tools/macos/notarize.sh "<path>/GameDev Agent Studio.app"
# APPLE_APP_PASSWORD is an app-specific password (appleid.apple.com → Sign-In and Security).
# Fails unless Apple's verdict is "Accepted" (the notary log is printed on rejection).
set -euo pipefail
APP="${1:?path to .app}"
: "${APPLE_ID:?APPLE_ID is not set}"
: "${APPLE_TEAM_ID:?APPLE_TEAM_ID is not set}"
: "${APPLE_APP_PASSWORD:?APPLE_APP_PASSWORD is not set}"
TMP="${RUNNER_TEMP:-$(mktemp -d)}"
ZIP="$TMP/gds-notarize.zip"
OUT="$TMP/gds-notary.json"
ditto -c -k --keepParent "$APP" "$ZIP"
auth=(--apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_PASSWORD")
xcrun notarytool submit "$ZIP" "${auth[@]}" --wait --timeout 45m --output-format json > "$OUT" || true
STATUS="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("status",""))' "$OUT" 2>/dev/null || true)"
ID="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("id",""))' "$OUT" 2>/dev/null || true)"
echo "Notarization: ${STATUS:-no result} (submission ${ID:-?})"
if [ "$STATUS" != "Accepted" ]; then
  if [ -n "$ID" ]; then xcrun notarytool log "$ID" "${auth[@]}" || true; fi
  echo "::error::notarization was not accepted (status: ${STATUS:-none})"
  exit 1
fi
xcrun stapler staple "$APP"
xcrun stapler validate "$APP"
spctl --assess --type execute --verbose=2 "$APP"
rm -f "$ZIP"
