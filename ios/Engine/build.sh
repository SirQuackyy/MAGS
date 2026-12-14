#!/bin/bash
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="$PROJECT_TEMP_DIR/mags-engine"
cd "$SRCROOT/Engine"
libs=()
for arch in $ARCHS; do
    case "$PLATFORM_NAME/$arch" in
        iphoneos/arm64) target=aarch64-apple-ios ;;
        iphonesimulator/arm64) target=aarch64-apple-ios-sim ;;
        iphonesimulator/x86_64) target=x86_64-apple-ios ;;
        *) echo "Unsupported platform $PLATFORM_NAME/$arch" >&2; exit 1 ;;
    esac
    cargo build --locked --release --target "$target"
    libs+=("$CARGO_TARGET_DIR/$target/release/libmags_level.a")
done
mkdir -p "$DERIVED_FILE_DIR"
xcrun lipo -create "${libs[@]}" -output "$DERIVED_FILE_DIR/libmags_level.a"
