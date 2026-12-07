#!/bin/sh
# Renders QS Launcher's Home screen to a PNG without touching the desktop: a 1920x1080 screen
# at 125%, egui's built-in fonts, and only the games in scripts/preview/library.toml.
# Usage: scripts/preview.sh <launcher binary> <out.png> [home|library|options|compat]   (needs xvfb-run)
set -eu
bin=$1
out=$2
export QS_PREVIEW_SCREEN="${3:-home}"
tmp=$(mktemp -d)
mkdir -p "$tmp/config" "$tmp/state"
cp "$(dirname "$0")/preview/library.toml" "$tmp/config/library.toml"
# The Compatibility page lists the runners in a home of its own: two GE-Proton builds.
if [ "$QS_PREVIEW_SCREEN" = compat ]; then
    export HOME="$tmp/home"
    mkdir -p "$HOME/.local/share/Steam/steamapps"
    for r in GE-Proton10-4 GE-Proton9-27; do
        mkdir -p "$HOME/.local/share/Steam/compatibilitytools.d/$r"
        touch "$HOME/.local/share/Steam/compatibilitytools.d/$r/proton"
    done
fi
QS_CONFIG_DIR="$tmp/config" QS_STATE_DIR="$tmp/state" QS_NO_STORES=1 QS_FONT_DIRS=/nonexistent \
    QS_SCREENSHOT="$out" WINIT_X11_SCALE_FACTOR=1.25 WAYLAND_DISPLAY= \
    timeout 60 xvfb-run -a -s "-screen 0 1920x1080x24" "$bin"
test -s "$out"
echo "saved $out"
