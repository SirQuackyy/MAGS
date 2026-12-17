#!/bin/bash
# Build an enrollment helper for an existing MAGS 71.2 account binding.
# Never modify the installed app or the macOS keychain.
set -euo pipefail
umask 077
cd "$(dirname "$0")/../.."
[[ $# -eq 1 && "$1" = /* && ! -e "$1" && ! -L "$1" ]] || {
    echo "Specify a new absolute output path for the signed helper." >&2; exit 2;
}
identity="${MAGS_LOCAL_SIGN_IDENTITY:-}"
if [[ -z "$identity" ]];then
    identity="$(/usr/bin/security find-identity -v -p codesigning | awk '/"Apple Development:/ {print $2}')"
fi
[[ "$identity" =~ ^[A-F0-9]{40}$ ]] || { echo "Select one signing certificate using MAGS_LOCAL_SIGN_IDENTITY." >&2;exit 2; }
xcrun swiftc -parse-as-library crates/gamedev-studio/DeviceSession.swift tools/macos/PhoneLogin.swift -o "$1"
codesign --force -s "$identity" -i studio.mags.phone-login --timestamp=none -o runtime "$1"
codesign --verify --strict "$1"
