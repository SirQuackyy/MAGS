#!/bin/bash
# GameDev Agent Studio — build from source and install on macOS (Apple Silicon or Intel).
#   bash tools/install.sh            # prerequisites + build + install to ~/Applications + launch
#   bash tools/install.sh --no-launch
# Everything else (Codex, ChatGPT sign-in, Unity Hub/Editor, Blender + MCP, API keys) is done
# from the app's Setup tab.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO="$PWD"
step() { printf '\n==> %s\n' "$1"; }

[ "$(uname -s)" = "Darwin" ] || { echo "This installer is for macOS (use tools/install.ps1 on Windows)."; exit 1; }

step "Checking prerequisites"
if ! xcode-select -p >/dev/null 2>&1; then
  echo "    The Xcode Command Line Tools are required (compiler + macOS SDK)."
  echo "    A dialog will open — click Install, wait for it to finish, then run this script again."
  xcode-select --install || true
  exit 1
fi
echo "    Xcode Command Line Tools: ok"

BREW=""
for b in /opt/homebrew/bin/brew /usr/local/bin/brew; do [ -x "$b" ] && BREW="$b" && break; done
if [ -z "$BREW" ]; then
  echo "    Homebrew not found. It is used for git and the tools the app installs later."
  echo "    Install it from https://brew.sh (paste the command shown there into Terminal), then re-run."
  exit 1
fi
eval "$("$BREW" shellenv)"
echo "    Homebrew: ok ($BREW)"
command -v git >/dev/null || { echo "    installing git"; HOMEBREW_NO_AUTO_UPDATE=1 brew install git; }

if ! command -v cargo >/dev/null && [ ! -x "$HOME/.cargo/bin/cargo" ]; then
  echo "    Rust is not installed. Installing rustup (the official Rust installer, https://rustup.rs) ..."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --default-toolchain none
fi
export PATH="$HOME/.cargo/bin:$PATH"
echo "    Rust: ok"

step "Building (release) in $REPO"
rustup toolchain install   # the version pinned in rust-toolchain.toml
cargo build --release -p gamedev-studio -p studio-mcp

step "Installing to ~/Applications"
mkdir -p "$HOME/Applications"
APP="$(tools/macos/bundle.sh target/release "$HOME/Applications" | tail -1)"
echo
echo "Installed: $APP"
echo "Next: the app opens on the Setup tab — follow its checklist (Codex, ChatGPT sign-in, Unity, Blender...)."
[ "${1:-}" = "--no-launch" ] || open "$APP"
