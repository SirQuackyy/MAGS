#!/usr/bin/env bash
# Development archives only. Run on a fresh GitHub-hosted worker after pin validation.
set -euo pipefail
[[ "$GITHUB_ACTIONS" == true && "$CI" == true ]]
[[ "$GITHUB_REPOSITORY" == SirQuackyy/MAGS && "$GITHUB_REF" == refs/heads/main ]]
[[ "$GITHUB_EVENT_NAME" == workflow_dispatch && "$(git rev-parse HEAD)" == "$CLIENT_SHA" ]]
[[ "$BUILD" =~ ^[1-9][0-9]*$ ]]
scratch=$(mktemp -d)
mkdir -p "native/$ROLE"
py=python3
if [[ "$ROLE" == Windows ]]; then py=python; fi
check=(--role "$ROLE" --build "$BUILD")

desktop() {
    [[ "$MAGS_COMPANION_DIGEST" =~ ^[a-f0-9]{64}$ ]]
    check+=(--companion-digest "$MAGS_COMPANION_DIGEST")
    "$py" tools/portable/companion.py stage target/release \
        --archive "components/MAGS-Companion-$PLATFORM.zip"
    "$py" tools/portable/companion.py verify target/release
    (
        cd tools/semantic
        dotnet new globaljson --sdk-version 8.0.100 --roll-forward latestFeature --force
        dotnet build -c Release -o ../../target/release/semantic
    )
    local cargo_flags=(--locked --release -p gamedev-studio)
    if [[ "$ROLE" == Linux ]]; then cargo_flags+=(--features gamedev-studio/linux-desktop); fi
    cargo build "${cargo_flags[@]}" -p studio-mcp
    if [[ "$ROLE" != macOS ]]; then
        # cargo test executes from the package crate, so this must be absolute.
        export MAGS_TEST_COMPANION_DIR="$GITHUB_WORKSPACE/target/release"
        cargo test "${cargo_flags[@]}" --bin gamedev-studio \
            worker::adapter::tests::staged_companion_matches_compiled_digest \
            -- --exact --ignored | tee "$scratch/embedded.log"
        grep -Fq 'test result: ok. 1 passed; 0 failed' "$scratch/embedded.log"
    fi
}

mac() {
    [[ "$(uname -m)" == arm64 ]]
    desktop
    MAGS_LOCAL_SIGN_IDENTITY='' MAGS_BUILD_NUMBER="$BUILD" bash tools/macos/bundle.sh target/release dist
    ditto -c -k --norsrc --keepParent dist/MAGS.app "$PACKAGE"
    ditto -x -k "$PACKAGE" "$scratch/unpacked"
    local app="$scratch/unpacked/MAGS.app"
    test "$(plutil -extract CFBundleVersion raw "$app/Contents/Info.plist")" = "$BUILD"
    codesign --verify --deep --strict "$app"
    test -x "$app/Contents/MacOS/mags-node"
    test -s "$app/Contents/Resources/AccountSync/clients/account-local.mjs"
    test -s "$app/Contents/Resources/AccountSync/clients/account-companion.mjs"
    python3 tools/macos/check_tools.py "$app/Contents/MacOS/gamedev-studio-mcp"
    PYTHONPATH=tools/ci python3 - "$app" <<'PY'
from native_evidence import MacBridge, smoke
from pathlib import Path
from tempfile import TemporaryDirectory
import sys

app = Path(sys.argv[1]).resolve()
with TemporaryDirectory() as tmp:
    home = Path(tmp).resolve()
    smoke.host_smoke(app / "Contents/MacOS", home)
    smoke.companion_smoke(MacBridge(app), home)
PY
}

windows() {
    desktop
    pwsh -NoProfile -File tools/portable/package-windows.ps1
    local root=gamedev-studio-windows-x64
    python tools/ci/native_evidence.py stamp "${check[@]}" --root "$root"
    # Keep the Windows updater's flat archive layout including the development stamp.
    python - "$root" "$PACKAGE" "$scratch/unpacked" <<'PY'
from pathlib import Path
import shutil, sys
root, archive, dest = map(Path, sys.argv[1:])
shutil.make_archive(str(archive.with_suffix("")), "zip", root)
shutil.unpack_archive(archive, dest)
PY
    python tools/portable/smoke.py "$scratch/unpacked"
}

linux() {
    desktop
    bash tools/linux/package.sh target/release dist
    local root=gamedev-studio-linux-x64
    python3 tools/ci/native_evidence.py stamp "${check[@]}" --root "dist/$root"
    tar -C dist --owner=0 --group=0 --numeric-owner -czf "$PACKAGE" "$root"
    tar -xzf "$PACKAGE" -C "$scratch"
    XDG_DATA_HOME="$scratch/data" XDG_BIN_HOME="$scratch/bin" \
        bash "$scratch/$root/install.sh" --no-launch
    local installed="$scratch/data/gamedev-studio/app"
    python3 tools/portable/smoke.py "$installed"
    bash tools/linux/check-runtime.sh "$installed"
}

ios() {
    [[ "$(uname -m)" == arm64 ]]
    rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios
    cargo test --locked --manifest-path ios/Engine/Cargo.toml -- --include-ignored
    local base=(-scheme MAGSCompanion -project ios/MAGSCompanion.xcodeproj -derivedDataPath "$scratch/xcode" -quiet)
    xcodebuild "${base[@]}" -destination 'generic/platform=iOS' -configuration Release \
        MAGS_APNS_ENVIRONMENT=production CODE_SIGNING_ALLOWED=NO build
    local products="$scratch/xcode/Build/Products"
    mkdir "$scratch/Payload"
    ditto "$products/Release-iphoneos/MAGSCompanion.app" "$scratch/Payload/MAGSCompanion.app"
    ditto -c -k --norsrc --keepParent "$scratch/Payload" "$PACKAGE"
    ditto -x -k "$PACKAGE" "$scratch/unpacked"
    local app="$scratch/unpacked/Payload/MAGSCompanion.app"
    test "$(plutil -extract CFBundleVersion raw "$app/Info.plist")" = "$BUILD"
    test "$(plutil -extract CFBundleIdentifier raw "$app/Info.plist")" = studio.mags.companion
    test "$(plutil -extract MAGSAPNSEnvironment raw "$app/Info.plist")" = production
    xcrun lipo "$app/MAGSCompanion" -verify_arch arm64
    xcrun vtool -arch arm64 -show-build "$app/MAGSCompanion" > "$scratch/device-platform.txt"
    grep -Eq 'platform[[:space:]]+IOS[[:space:]]*$' "$scratch/device-platform.txt"

    # This exercises the same source in a simulator. Never call it physical-device evidence.
    xcodebuild "${base[@]}" -destination 'generic/platform=iOS Simulator' -configuration Debug build
    local id data
    id=$(xcrun simctl list devices available -j | python3 -c \
        'import json,sys; print(next(d["udid"] for group in json.load(sys.stdin)["devices"].values() for d in group if d["name"].startswith("iPhone")))')
    xcrun simctl bootstatus "$id" -b
    xcrun simctl install "$id" "$products/Debug-iphonesimulator/MAGSCompanion.app"
    data="$(xcrun simctl get_app_container "$id" studio.mags.companion data)/Documents"
    test ! -e "$data/verified-layout.json"
    test ! -e "$data/verified-route.json"
    xcrun simctl launch "$id" studio.mags.companion --verify-offline --verify-route
    for i in {1..105}; do test -s "$data/verified-route.json" && break; sleep 1; done
    python3 - "$data" <<'PY'
from pathlib import Path
import json, sys
board, route = [json.loads((Path(sys.argv[1]) / f"verified-{name}.json").read_bytes())
                for name in ("layout", "route")]
grid = "".join(board["grid"])
if not ((board["seed"], board["width"], board["height"]) == (42, 48, 32)
        and len(board["rooms"]) == 14 and board["validation"]["ok"]
        and board["validation"]["goalReachable"] and grid.index("S") == route["start"]
        and grid.index("G") == route["goal"] == route["position"]
        and board["validation"]["pathLength"] == route["steps"] == 73):
    raise SystemExit("Simulator offline route did not match the reference")
PY
    xcrun simctl terminate "$id" studio.mags.companion
}

rustup toolchain install
case "$ROLE" in
    macOS) mac ;;
    Windows) windows ;;
    Linux) linux ;;
    iOS) ios ;;
    *) exit 2 ;;
esac
"$py" tools/ci/native_evidence.py preflight "${check[@]}" --package "$PACKAGE" \
    --output "native/$ROLE/$ROLE.preflight.json"
"$py" tools/ci/private_native.py handoff
