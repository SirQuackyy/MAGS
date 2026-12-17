#!/bin/bash
# Hardware integration check. Only synthetic data is used.
set -euo pipefail
umask 077
root="$(cd "$(dirname "$0")/../.." && pwd)"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
cd "$dir"
cp "$root/crates/gamedev-studio/src/device_session.rs" .
cp "$root/tools/macos/device-session-check.rs" exercise.rs
xcrun swiftc -O -parse-as-library -emit-library -static -module-name MagsDeviceSession \
  "$root/crates/gamedev-studio/DeviceSession.swift" -o libMagsDeviceSession.a
runtime="$(dirname "$(dirname "$(xcrun --find swiftc)")")/lib/swift/macosx"
for i in first second; do
  rustc --edition 2021 --cfg "$i" exercise.rs -L . -L "$runtime" -L /usr/lib/swift -lstatic=MagsDeviceSession -o "$i"
done
mkdir test-profile
./first test-profile
./second test-profile
