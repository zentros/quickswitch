#!/bin/sh
# Renders QS Launcher's Home screen to a PNG without touching the desktop: a 1920x1080 screen
# at 125%, egui's built-in fonts, and only the games in scripts/preview/library.toml.
# Usage: scripts/preview.sh <launcher binary> <out.png> [home|library|options|compat|tools|files]   (needs xvfb-run)
set -eu
bin=$1
out=$2
export QS_PREVIEW_SCREEN="${3:-home}"
tmp=$(mktemp -d)
mkdir -p "$tmp/config" "$tmp/state"
covers=$(cd "$(dirname "$0")/preview/covers" && pwd)
sed "s|@COVERS@|$covers|" "$(dirname "$0")/preview/library.toml" > "$tmp/config/library.toml"
# The Compatibility pages list the runners in a home of its own: two GE-Proton builds, and one
# the launcher downloaded.
if [ "$QS_PREVIEW_SCREEN" = compat ] || [ "$QS_PREVIEW_SCREEN" = tools ]; then
    export HOME="$tmp/home"
    mkdir -p "$HOME/.local/share/Steam/steamapps"
    for r in GE-Proton10-4 GE-Proton9-27; do
        mkdir -p "$HOME/.local/share/Steam/compatibilitytools.d/$r"
        touch "$HOME/.local/share/Steam/compatibilitytools.d/$r/proton"
    done
    mkdir -p "$HOME/.local/share/qs-launcher/runners/GE-Proton10-1"
    touch "$HOME/.local/share/qs-launcher/runners/GE-Proton10-1/proton"
fi
# Add a game browses a home of its own: folders, a game's installer and a game.
if [ "$QS_PREVIEW_SCREEN" = files ]; then
    export HOME="$tmp/home"
    mkdir -p "$HOME/Downloads" "$HOME/Games/Star Runner" "$HOME/Music"
    touch "$HOME/setup_cyber_drift_1.2.exe" "$HOME/Star Runner.exe" "$HOME/notes.txt"
fi
QS_CONFIG_DIR="$tmp/config" QS_STATE_DIR="$tmp/state" QS_NO_STORES=1 QS_FONT_DIRS=/nonexistent \
    QS_SCREENSHOT="$out" WINIT_X11_SCALE_FACTOR=1.25 WAYLAND_DISPLAY= \
    timeout 60 xvfb-run -a -s "-screen 0 1920x1080x24" "$bin"
test -s "$out"
echo "saved $out"
