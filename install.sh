#!/usr/bin/env bash
# Installs the applet for the current user. No sudo.
#   ./install.sh           download the newest release
#   ./install.sh --build   build from this copy of the source (needs Rust)
set -euo pipefail

REPO=NikolayBalkandzhiyski/popos-cosmic-session-restore-manager
NAME=cosmic-ext-applet-session-manager
ID=io.github.NikolayBalkandzhiyski.CosmicSessionManager
BIN="$HOME/.local/bin"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"

[ "$(id -u)" -ne 0 ] || { echo "Run this as your normal user, not with sudo." >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

if [ "${1:-}" = "--build" ]; then
    cd "$(dirname "$(readlink -f "$0")")"
    cargo build --release --locked
    cp "target/release/$NAME" "resources/$ID.desktop" "resources/$ID-symbolic.svg" "$tmp/"
else
    [ "$(uname -m)" = x86_64 ] || { echo "No ready-made build for $(uname -m). Use: ./install.sh --build" >&2; exit 1; }
    url="https://github.com/$REPO/releases/latest/download"
    file="$NAME-x86_64.tar.gz"
    echo "Downloading $file"
    curl -fsSL -o "$tmp/$file" "$url/$file"
    curl -fsSL -o "$tmp/$file.sha256" "$url/$file.sha256"
    (cd "$tmp" && sha256sum -c "$file.sha256")
    tar -xzf "$tmp/$file" -C "$tmp"
fi

mkdir -p "$BIN" "$DATA/applications" "$DATA/icons/hicolor/scalable/apps"
install -m755 "$tmp/$NAME" "$BIN/$NAME"
install -m644 "$tmp/$ID-symbolic.svg" "$DATA/icons/hicolor/scalable/apps/"
sed "s|@BIN@|$BIN/$NAME|" "$tmp/$ID.desktop" > "$DATA/applications/$ID.desktop"

echo
echo "Installed. Add it to your panel:"
echo "  Settings > Desktop > Panel (or Dock) > Applets > Add applet > Session Manager"
echo "If you updated it, log out and in to run the new version."
