#!/bin/bash
# Install the signed-in user's supervisor. Never run as root.
set -euo pipefail
umask 077
[[ "$(id -u)" != 0 ]]
label=studio.mags.account-runner
domain="gui/$(id -u)"
folder="$HOME/Library/LaunchAgents"
plist="$folder/$label.plist"
case "${1:-status}" in
  install)
    app="${2:-/Applications/MAGS.app}"
    [[ "$app" = /* && ! -L "$app" && -x "$app/Contents/MacOS/gamedev-studio" ]]
    [[ -x "$app/Contents/MacOS/mags-node" && -f "$app/Contents/Resources/AccountSync/clients/account-companion.mjs" ]]
    codesign --verify --strict --deep "$app"
    [[ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" = dev.gamedev-studio.app ]]
    [[ "$(plutil -extract MAGSAccountRunner raw "$app/Contents/Info.plist")" = true ]]
    mkdir -p "$folder"
    tmp="$(mktemp "$folder/.mags-runner.XXXXXXXX")"
    trap 'if test -f "$tmp"; then unlink "$tmp"; fi' EXIT
    plutil -create xml1 "$tmp"
    plutil -insert Label -string "$label" "$tmp"
    plutil -insert ProgramArguments -json '[]' "$tmp"
    plutil -insert ProgramArguments.0 -string "$app/Contents/MacOS/gamedev-studio" "$tmp"
    plutil -insert ProgramArguments.1 -string '--mags-runner' "$tmp"
    plutil -insert RunAtLoad -bool YES "$tmp"
    plutil -insert KeepAlive -bool YES "$tmp"
    plutil -insert ThrottleInterval -integer 15 "$tmp"
    # The background QoS clamp propagates to the relay and Unity. With
    # concurrent compilers that can delay a heartbeat for several minutes.
    plutil -insert ProcessType -string Standard "$tmp"
    plutil -insert LimitLoadToSessionType -string Aqua "$tmp"
    plutil -lint "$tmp"
    if [[ -e "$plist" || -L "$plist" ]]; then
      [[ -f "$plist" && ! -L "$plist" ]] || exit 1
      if ! cmp -s "$tmp" "$plist"; then
        # Only upgrade the exact managed legacy file. Leave custom jobs alone.
        plutil -replace ProcessType -string Background "$tmp"
        cmp -s "$tmp" "$plist" || { echo "Existing runner configuration differs" >&2; exit 1; }
        plutil -replace ProcessType -string Standard "$tmp"
        mv "$tmp" "$plist"
      fi
    else
      mv "$tmp" "$plist"
    fi
    if ! launchctl print "$domain/$label" >/dev/null 2>&1; then
      launchctl bootstrap "$domain" "$plist"
    fi
    ;;
  status) launchctl print "$domain/$label" | grep -E 'state =|pid =|last exit code =' ;;
  *) echo "Usage: $0 install [MAGS.app path] | status" >&2;exit 2 ;;
esac
