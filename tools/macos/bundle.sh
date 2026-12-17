#!/bin/bash
# Wrap the release binaries into "MAGS.app" (ad-hoc signed, not notarized).
#   tools/macos/bundle.sh <dir with gamedev-studio + gamedev-studio-mcp> <output dir>
set -euo pipefail
BIN="${1:?bin dir}"
OUT="${2:?output dir}"
APP="$OUT/MAGS.app"
VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$(dirname "$0")/../../Cargo.toml" | head -1)"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [[ -d "$BIN/semantic" ]]; then cp -R "$BIN/semantic" "$APP/Contents/Resources/"; fi
cp "$BIN/gamedev-studio" "$BIN/gamedev-studio-mcp" "$APP/Contents/MacOS/"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cp "$ROOT/LICENSE" "$ROOT/NOTICE" "$APP/Contents/Resources/"
if [[ "$(uname -m)" == arm64 ]]; then
    python3 "$ROOT/tools/macos/build_jolt.py" "$APP/Contents/Resources"
fi
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>MAGS</string>
  <key>CFBundleDisplayName</key><string>MAGS</string>
  <key>CFBundleIdentifier</key><string>dev.gamedev-studio.app</string>
  <key>CFBundleExecutable</key><string>gamedev-studio</string>
  <key>MAGSAccountRunner</key><true/>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION:-0.1.0}</string>
  <key>CFBundleVersion</key><string>${VERSION:-0.1.0}</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Voice Quick Edit records your voice while you hold the push-to-talk key and turns it into a prompt.</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
</dict>
</plist>
PLIST
# Private releases supply the preverified account adapter and Node executable.
if [[ -d "$BIN/AccountSync" || -e "$BIN/mags-node" ]]; then
    test -x "$BIN/mags-node"
    test -f "$BIN/AccountSync/clients/account-companion.mjs"
    cp "$BIN/mags-node" "$APP/Contents/MacOS/"
    cp -R "$BIN/AccountSync" "$APP/Contents/Resources/"
fi
# Prepare nested helpers before signing the application below.
xcrun swiftc -O "$ROOT/tools/macos/ToolLibrary.swift" "$ROOT/ios/MAGS/RepositoryBridge.swift" -o "$APP/Contents/MacOS/mags-workspace"
mkdir -p "$APP/Contents/Resources"
cp "$ROOT/ios/MAGS/ToolLibrary.html" "$ROOT/ios/MAGS/Repository.html" "$ROOT/ios/MAGS/AssetModel.html" "$APP/Contents/Resources/"
mkdir -p "$APP/Contents/Resources/AssetViewer"
cp "$ROOT/ios/MAGS/AssetViewer/"* "$APP/Contents/Resources/AssetViewer/"
codesign --force --deep --sign - "$APP"
# Locally installed runners can opt into a stable Apple signing identity.
# The ad-hoc designated requirement changes every time the binary changes.
# CI distribution signing remains a separate step in sign.sh.
if [[ -n "${MAGS_LOCAL_SIGN_IDENTITY:-}" ]]; then
    codesign --force --sign "$MAGS_LOCAL_SIGN_IDENTITY" --identifier dev.gamedev-studio.app "$APP"
fi
codesign --verify --deep --strict "$APP"
python3 "$ROOT/tools/macos/check_tools.py" "$APP/Contents/MacOS/gamedev-studio-mcp"
# The hosted Mac can be a VM without Metal. Distinguish that condition
# from a startup, layout or paint failure on a graphics-capable runner.
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
    gpu="$(xcrun swift -e 'import Metal; print(MTLCreateSystemDefaultDevice() == nil ? "absent" : "available")')"
    if [[ "$gpu" == absent ]]; then
        echo "::warning::Native UI check skipped because this runner has no Metal device. Run tools/macos/check_ui.py on a Mac with a display."
    else
        python3 "$ROOT/tools/macos/check_ui.py" "$APP"
    fi
fi
echo "$APP"
