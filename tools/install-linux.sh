#!/bin/bash
# MAGS — install on Linux (x86_64, Wayland or X11).
#   bash tools/install-linux.sh            # source checkout: check deps, cargo build --release, install, launch
#   bash install.sh                        # extracted gamedev-studio-linux-x64.tar.gz: install the prebuilt binaries
#   … --no-launch                          # don't start the app afterwards
#   … --uninstall                          # remove the app (keeps settings and data)
# Installs to ~/.local/share/gamedev-studio/app, adds ~/.local/share/applications/gamedev-studio.desktop
# (app menu) and a ~/.local/bin/gamedev-studio link. Codex, Unity Hub/Editor, Blender + MCP and API
# keys are set up from the app's Setup tab. Settings → Updates keeps the install up to date.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
LAUNCH=1
UNINSTALL=0
for a in "$@"; do
  case "$a" in
    --no-launch) LAUNCH=0 ;;
    --uninstall) UNINSTALL=1 ;;
    -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
    *) echo "unknown option: $a (see --help)"; exit 2 ;;
  esac
done
[ "$(uname -s)" = "Linux" ] || { echo "This installer is for Linux (macOS: tools/install.sh, Windows: tools/install.ps1)."; exit 1; }

DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
APP_DIR="$DATA/gamedev-studio/app"
DESKTOP="$DATA/applications/gamedev-studio.desktop"
LINK="${XDG_BIN_HOME:-$HOME/.local/bin}/gamedev-studio"
if [ "$UNINSTALL" = 0 ] && [ ! -x /usr/bin/secret-tool ]; then
  echo "Account sync needs Secret Service and /usr/bin/secret-tool (libsecret-tools on Debian or Ubuntu). Local projects are available offline."
fi
step() { printf '\n==> %s\n' "$1"; }

if [ "$UNINSTALL" = 1 ]; then
  rm -rf "$APP_DIR"
  rm -f "$DESKTOP"
  if [ -L "$LINK" ]; then rm -f "$LINK"; fi
  echo "Removed the app. Settings (~/.config/gamedev-studio) and data ($DATA/gamedev-studio) were kept."
  exit 0
fi

if [ -x "$HERE/gamedev-studio" ] && [ -x "$HERE/gamedev-studio-mcp" ]; then
  step "Installing the prebuilt binaries from $HERE"
  SRC="$HERE"
  README="$HERE/README.md"
  SETUP="$HERE/SETUP.md"
  DESKTOP_SRC="$HERE/gamedev-studio.desktop"
else
  REPO="$(cd "$HERE/.." && pwd)"
  [ -f "$REPO/Cargo.toml" ] && [ -d "$REPO/crates/gamedev-studio" ] || {
    echo "Run this from a source checkout (bash tools/install-linux.sh) or from an extracted release tarball (bash install.sh)."
    exit 1
  }
  step "Checking prerequisites"
  missing=()
  for c in cc pkg-config git; do command -v "$c" >/dev/null 2>&1 || missing+=("$c"); done
  if command -v pkg-config >/dev/null 2>&1; then
    for p in xkbcommon xkbcommon-x11 wayland-client x11-xcb fontconfig freetype2; do
      pkg-config --exists "$p" || missing+=("lib:$p")
    done
  fi
  if [ ${#missing[@]} -gt 0 ]; then
    echo "    Missing: ${missing[*]}"
    echo "    Debian/Ubuntu: sudo apt install build-essential pkg-config git libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libvulkan1 mesa-vulkan-drivers"
    echo "    Fedora:        sudo dnf install gcc pkgconf-pkg-config git libxkbcommon-devel libxkbcommon-x11-devel wayland-devel libX11-devel libxcb-devel fontconfig-devel freetype-devel vulkan-loader mesa-vulkan-drivers"
    echo "    Arch:          sudo pacman -S --needed base-devel pkgconf git libxkbcommon libxkbcommon-x11 wayland libx11 libxcb fontconfig freetype2 vulkan-icd-loader"
    echo "    Then run this script again."
    exit 1
  fi
  echo "    compiler, pkg-config, git and the desktop libraries: ok"
  if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then export PATH="$HOME/.cargo/bin:$PATH"; fi
  if ! command -v cargo >/dev/null 2>&1; then
    echo "    Rust is required. Install it from https://rustup.rs, open a new terminal, then run this script again."
    exit 1
  fi
  step "Building (release, Wayland + X11) — the first build takes a while"
  SRC="${CARGO_TARGET_DIR:-$REPO/target}/release"
  if [[ "$SRC" != /* ]]; then SRC="$REPO/$SRC"; fi
  if [[ -n "${MAGS_COMPANION_DIGEST:-}" || -e "$SRC/AccountSync" || -e "$SRC/mags-node" ]]; then
    python3 "$REPO/tools/portable/companion.py" verify "$SRC"
  fi
  (cd "$REPO" && cargo build --release -p gamedev-studio -p studio-mcp --features gamedev-studio/linux-desktop)
  README="$REPO/README.md"
  SETUP="$REPO/docs/SETUP.md"
  DESKTOP_SRC="$REPO/tools/linux/gamedev-studio.desktop"
fi

if [[ -e "$SRC/AccountSync" || -e "$SRC/mags-node" ]]; then
  [[ -x "$SRC/mags-node" && -f "$SRC/AccountSync/manifest.json" && -f "$SRC/AccountSync/clients/account-companion.mjs" ]] || {
    echo "Incomplete Companion package. Nothing was installed." >&2
    exit 1
  }
fi
step "Installing to $APP_DIR"
mkdir -p "$APP_DIR" "$(dirname "$DESKTOP")" "$(dirname "$LINK")"
if [ "$SRC" -ef "$APP_DIR" ]; then
  echo "    (running from the install folder: refreshing the menu entry and link only)"
else
  # write next to the old files and rename: works while an older studio is still running
  for f in gamedev-studio gamedev-studio-mcp; do
    install -m 0755 "$SRC/$f" "$APP_DIR/.$f.new"
    mv -f "$APP_DIR/.$f.new" "$APP_DIR/$f"
  done
  for f in "$README" "$SETUP" "$DESKTOP_SRC"; do
    if [ -f "$f" ]; then install -m 0644 "$f" "$APP_DIR/"; fi
  done
  if [ -d "$SRC/semantic" ] && [ "$SRC" != "$APP_DIR" ]; then
    mkdir -p "$APP_DIR/semantic"
    cp -R "$SRC/semantic/." "$APP_DIR/semantic/"
  fi
  if [ -f "$SRC/AccountSync/manifest.json" ] && [ -x "$SRC/mags-node" ]; then
    install -m 0755 "$SRC/mags-node" "$APP_DIR/.mags-node.new"
    mv -f "$APP_DIR/.mags-node.new" "$APP_DIR/mags-node"
    mkdir -p "$APP_DIR/AccountSync"
    cp -R "$SRC/AccountSync/." "$APP_DIR/AccountSync/"
  fi
  install -m 0755 "$0" "$APP_DIR/install.sh"
fi

EXE="$APP_DIR/gamedev-studio"
{
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      Exec=*) printf 'Exec="%s"\n' "$EXE" ;;
      TryExec=*|'# '*) ;;
      *) printf '%s\n' "$line" ;;
    esac
  done < "$DESKTOP_SRC"
  printf 'TryExec=%s\n' "$EXE"
} > "$DESKTOP.tmp"
mv -f "$DESKTOP.tmp" "$DESKTOP"
chmod 0644 "$DESKTOP"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$(dirname "$DESKTOP")" >/dev/null 2>&1 || true
if [ -e "$LINK" ] && [ ! -L "$LINK" ]; then
  echo "    $LINK exists and is not a link; leaving it alone"
else
  ln -sfn "$EXE" "$LINK"
fi
echo "    app:        $EXE"
echo "    menu entry: $DESKTOP"
echo "    command:    $LINK"
case ":$PATH:" in *":$(dirname "$LINK"):"*) ;; *) echo "    (add $(dirname "$LINK") to PATH to start it with 'gamedev-studio')" ;; esac
echo "    Secrets (API keys) are kept in memory only on Linux; set them as environment variables to persist."

if [ "$LAUNCH" = 1 ]; then
  if [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ]; then
    step "Launching"
    nohup "$EXE" >/dev/null 2>&1 &
  else
    echo "    No graphical session detected; start MAGS from the app menu."
  fi
fi
