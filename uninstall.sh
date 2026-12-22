#!/usr/bin/env bash
# Removes the applet. Saved sessions are kept unless you say otherwise.
set -euo pipefail

NAME=cosmic-ext-applet-session-manager
ID=io.github.NikolayBalkandzhiyski.CosmicSessionManager
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"

rm -f "$HOME/.local/bin/$NAME" "$DATA/applications/$ID.desktop" \
    "$DATA/icons/hicolor/scalable/apps/$ID-symbolic.svg"

config="${XDG_CONFIG_HOME:-$HOME/.config}/$NAME"
state="${XDG_STATE_HOME:-$HOME/.local/state}/$NAME"
if [ -d "$config" ] || [ -d "$state" ]; then
    read -r -p "Also delete your saved sessions? [y/N] " answer || answer=""
    if [[ $answer == [yY] ]]; then
        rm -rf "$config" "$state" "${XDG_CONFIG_HOME:-$HOME/.config}/cosmic/$ID"
        echo "Saved sessions deleted."
    else
        echo "Saved sessions kept in $config"
    fi
fi
echo "Removed. If it was on your panel, remove it in Settings > Desktop > Panel > Applets."
