#!/bin/sh
# Install claude-autopilot. Usage:
#   curl -fsSL https://raw.githubusercontent.com/ibrahimthecosmic/claude-autopilot/main/install.sh | sh
#
# Environment:
#   CLAUDE_AUTOPILOT_INSTALL_DIR   where to put the binary (default: ~/.local/bin)
#   CLAUDE_AUTOPILOT_VERSION       a tag such as v0.1.0 (default: the latest release)
set -eu

REPO="ibrahimthecosmic/claude-autopilot"
BIN="claude-autopilot"
INSTALL_DIR="${CLAUDE_AUTOPILOT_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${CLAUDE_AUTOPILOT_VERSION:-latest}"

die() { printf 'install.sh: %s\n' "$1" >&2; exit 1; }

os=$(uname -s)
arch=$(uname -m)
case "$os-$arch" in
  Linux-x86_64|Linux-amd64) asset="$BIN-linux-x86_64" ;;
  Linux-*) die "no $arch binary is published yet - build from source: cargo install --git https://github.com/$REPO --locked $BIN" ;;
  *) die "claude-autopilot runs on Linux only (it drives a Linux pty)" ;;
esac

if [ "$VERSION" = latest ]; then
  url="https://github.com/$REPO/releases/latest/download/$asset"
else
  url="https://github.com/$REPO/releases/download/$VERSION/$asset"
fi

if command -v curl >/dev/null 2>&1; then
  fetch() { curl -fsSL "$1" -o "$2"; }
elif command -v wget >/dev/null 2>&1; then
  fetch() { wget -qO "$2" "$1"; }
else
  die "neither curl nor wget is available"
fi

tmp=$(mktemp) || die "could not create a temporary file"
trap 'rm -f "$tmp"' EXIT INT TERM

printf 'Downloading %s (%s)...\n' "$asset" "$VERSION"
fetch "$url" "$tmp" || die "download failed - does the release exist? $url"

# Refuse an HTML error page renamed to look like a binary.
head -c 4 "$tmp" | grep -q ELF || die "downloaded file is not a Linux executable"

mkdir -p "$INSTALL_DIR" || die "could not create $INSTALL_DIR"
chmod 755 "$tmp"
mv -f "$tmp" "$INSTALL_DIR/$BIN" || die "could not install to $INSTALL_DIR (try CLAUDE_AUTOPILOT_INSTALL_DIR=/usr/local/bin with sudo)"
trap - EXIT INT TERM

# No --version check here: the wrapper passes every argument to the real
# claude, so `claude-autopilot --version` prints Claude Code's version.
printf 'Installed %s\n' "$INSTALL_DIR/$BIN"

case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) printf '\n%s is not on your PATH. Add it with:\n  export PATH="%s:$PATH"\n' "$INSTALL_DIR" "$INSTALL_DIR" ;;
esac

printf '\nTo make `claude` mean the wrapper, add to ~/.bashrc or ~/.zshrc:\n  alias claude=%s\n' "$BIN"
