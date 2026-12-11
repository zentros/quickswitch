#!/bin/sh
# Installs the QuickSwitch service for the current user (no root):
#   ~/.local/bin/{qs-service,qs-wrap,qs-overlay,qs}
#   ~/.config/systemd/user/quickswitch.service (enabled and started unless --no-start)
# For Steam's console mode, use your distribution's Steam session (see
# docs/FUNCTIONALITY-ONLY.md, "Steam session"); the service works in it as on the desktop.
#
# From a checkout:  cargo build --release -p qs-service -p qs-overlay -p qs && scripts/service/install.sh
#
# Options:
#   --bindir DIR   where the programs go (default ~/.local/bin)
#   --no-start     install and enable, but don't start now
#   --no-enable    install only (start it yourself: systemctl --user start quickswitch)
#   --uninstall    stop, disable and remove (thaws every suspended game first)
set -eu

here=$(cd "$(dirname "$0")" && pwd)
src=$(cd "$here/../.." 2> /dev/null && pwd || echo "$here")
bindir=$HOME/.local/bin start=1 enable=1 uninstall=0
unitdir=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
while [ $# -gt 0 ]; do
  case $1 in
    --bindir) bindir=${2%/}; shift ;;
    --no-start) start=0 ;;
    --no-enable) enable=0 start=0 ;;
    --uninstall) uninstall=1 ;;
    -h | --help) sed -n '2,/^set -eu/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "install.sh: unknown option $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done

if [ "$(id -u)" = 0 ]; then
  echo "install.sh: run this as yourself, not root (it installs a user service)" >&2
  exit 1
fi

# Couch mode (Steam in a gamescope window on the desktop) was dropped for Steam's own session:
# take away what earlier versions installed. A couch Steam still running is left alone.
old_couch() {
  rm -f "$bindir/qs-couch" "${XDG_DATA_HOME:-$HOME/.local/share}/applications/qs-couch.desktop"
  rm -rf "${XDG_DATA_HOME:-$HOME/.local/share}/quickswitch/couch"
}

if [ "$uninstall" = 1 ]; then
  systemctl --user disable --now quickswitch.service 2> /dev/null || true
  "$bindir/qs" recover 2> /dev/null || true
  rm -f "$unitdir/quickswitch.service" "$bindir/qs-service" "$bindir/qs-wrap" "$bindir/qs-overlay"
  old_couch
  systemctl --user daemon-reload
  echo "QuickSwitch service removed (qs and your settings in ~/.config/quickswitch are kept)."
  echo "Remember to take 'qs-wrap %command%' out of your games' Steam launch options."
  exit 0
fi

pick() { for f in "$@"; do [ -x "$f" ] && { echo "$f"; return; }; done; echo "install.sh: can't find $1 (build with cargo build --release first)" >&2; exit 1; }
for b in qs-service qs-wrap qs-overlay qs; do
  f=$(pick "$here/$b" "$src/target/release/$b")
  install -D -m 755 "$f" "$bindir/$b"
done
old_couch

mkdir -p "$unitdir"
sed "s|@BINDIR@|$bindir|g" "$here/quickswitch.service" > "$unitdir/quickswitch.service"
systemctl --user daemon-reload
if [ "$enable" = 1 ]; then
  # reenable: earlier versions were wanted by graphical-session.target.
  systemctl --user reenable quickswitch.service
  if [ "$start" = 1 ]; then systemctl --user restart quickswitch.service; fi
fi

# Controllers: the shortcut reads /dev/input/event*; logind gives the seat's user access to
# joysticks when they connect (uaccess). Warn only about a connected one that can't be read.
for d in /dev/input/by-id/*-event-joystick; do
  if [ -e "$d" ] && [ ! -r "$d" ]; then
    echo "note: can't read $d; the controller shortcut won't see it (docs/FUNCTIONALITY-ONLY.md, Troubleshooting)."
  fi
done

cat << EOT

QuickSwitch service installed in $bindir.
Games: Steam usually runs each game in a scope of its own, which QuickSwitch uses (check with
'qs sessions' while a game runs). If yours isn't listed, add to its Launch Options:
  $bindir/qs-wrap %command%
Desktop: hold View+Menu (Back+Start) for half a second to suspend or resume.
Steam's own session (gamescope): the Guide button suspends the game, Resume resumes it.
Status: qs sessions   Diagnose: qs-service --probe   Log: journalctl --user -u quickswitch -f
Emergency (a game stays frozen): qs recover
EOT
