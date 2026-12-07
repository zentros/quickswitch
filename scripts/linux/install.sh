#!/bin/sh
# Installs QS Launcher and its gamescope session (docs/LINUX.md §3, §9). Run it from the release
# tarball, or from a checkout after `cargo build --release -p qs-launcher -p qs-touchpad`:
#
#   sudo ./install.sh                 # to /usr/local; then `sudo qs-launcher-setup` to boot into it
#   sudo ./install.sh --uninstall
#
# Options:
#   --prefix DIR     where to install (default /usr/local; packages use /usr)
#   --destdir DIR    stage into DIR instead of the live system (packages); skips setcap and udev
#   --bin FILE       the QSLauncher binary (default: next to this script, else target/release)
#   --touchpad FILE  libqs_touchpad.so, tap to click in the session (default: found like --bin)
#   --no-wake        leave out the udev rule that lets controllers wake the PC
#   --no-setcap      don't give QSLauncher cap_sys_nice (needed to pause Steam games)
#   --uninstall      remove what an earlier install put on this system
set -eu

here=$(cd "$(dirname "$0")" && pwd)
prefix=/usr/local destdir='' bin='' touchpad='' wake=1 setcap=1 uninstall=0
while [ $# -gt 0 ]; do
  case $1 in
    --prefix) prefix=${2%/}; shift ;;
    --destdir) destdir=${2%/}; shift ;;
    --bin) bin=$2; shift ;;
    --touchpad) touchpad=$2; shift ;;
    --no-wake) wake=0 ;;
    --no-setcap) setcap=0 ;;
    --uninstall) uninstall=1 ;;
    -h | --help) sed -n '2,/^set -eu/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "install.sh: unknown option $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done

manifest=$prefix/share/qs-launcher/installed-files

if [ "$uninstall" = 1 ]; then
  [ -f "$manifest" ] || { echo "install.sh: nothing installed under $prefix ($manifest is missing)" >&2; exit 1; }
  # Booting into the launcher is undone first, while its setup script is still there.
  [ -x "$prefix/bin/qs-launcher-setup" ] && "$prefix/bin/qs-launcher-setup" --off --quiet || true
  while IFS= read -r f; do rm -f "$f"; done < "$manifest"
  rm -f "$manifest"
  rmdir "$prefix/share/qs-launcher" "$prefix/share/licenses/qs-launcher" "$prefix/lib/qs-launcher" 2>/dev/null || true
  command -v udevadm > /dev/null && udevadm control --reload-rules 2> /dev/null || true
  echo "QS Launcher removed. Your games, settings and Wine prefixes in your home folder are kept."
  exit 0
fi

# The files sit next to this script in the tarball, or around it in a checkout.
pick() { for f in "$@"; do [ -e "$f" ] && { echo "$f"; return; }; done; echo "install.sh: can't find $1" >&2; exit 1; }
src=$(cd "$here/../.." 2> /dev/null && pwd || echo "$here")
bin=$(pick ${bin:+"$bin"} "$here/QSLauncher" "$src/target/release/QSLauncher")
touchpad=$(pick ${touchpad:+"$touchpad"} "$here/libqs_touchpad.so" "$src/target/release/libqs_touchpad.so")
licence=$(pick "$here/qs-icons.LICENSE.txt" "$src/bins/qs-launcher/assets/qs-icons.LICENSE.txt")

# Session files: display managers read /usr/share/wayland-sessions (LightDM reads only that), so
# use it unless /usr is read-only (Bazzite and other image-based systems), then the prefix's.
sessions=$prefix/share/wayland-sessions
if [ "$prefix" != /usr ] && [ -z "$destdir" ] && mkdir -p /usr/share/wayland-sessions 2> /dev/null &&
  touch /usr/share/wayland-sessions/.qs-probe 2> /dev/null; then
  rm -f /usr/share/wayland-sessions/.qs-probe
  sessions=/usr/share/wayland-sessions
fi
if [ "$prefix" = /usr ]; then rules=/usr/lib/udev/rules.d; else rules=/etc/udev/rules.d; fi

installed=
put() { # mode source target
  install -D -m "$1" "$2" "$destdir$3"
  installed="$installed$3
"
}
put 755 "$bin" "$prefix/bin/QSLauncher"
put 755 "$(pick "$here/qs-launcher-session")" "$prefix/bin/qs-launcher-session"
# Preloaded into gamescope by the session script, which looks for it in ../lib/qs-launcher.
put 755 "$touchpad" "$prefix/lib/qs-launcher/libqs_touchpad.so"
put 755 "$(pick "$here/qs-launcher-setup")" "$prefix/bin/qs-launcher-setup"
put 644 "$licence" "$prefix/share/licenses/qs-launcher/qs-icons.LICENSE.txt"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
sed "s|^Exec=.*|Exec=$prefix/bin/qs-launcher-session|" "$(pick "$here/qs-launcher.desktop")" > "$tmp/qs-launcher.desktop"
put 644 "$tmp/qs-launcher.desktop" "$sessions/qs-launcher.desktop"
if [ "$wake" = 1 ]; then
  put 755 "$(pick "$here/qs-wake-device")" "$prefix/bin/qs-wake-device"
  sed "s|/usr/local/bin/qs-wake-device|$prefix/bin/qs-wake-device|" "$(pick "$here/99-qs-launcher-wake.rules")" > "$tmp/wake.rules"
  put 644 "$tmp/wake.rules" "$rules/99-qs-launcher-wake.rules"
fi

[ -n "$destdir" ] && exit 0

mkdir -p "$(dirname "$manifest")"
printf '%s' "$installed" > "$manifest"
if [ "$setcap" = 1 ]; then
  setcap cap_sys_nice+ep "$prefix/bin/QSLauncher" 2> /dev/null ||
    echo "note: couldn't give QSLauncher cap_sys_nice (install setcap, from libcap); Steam games then can't be paused"
fi
[ "$wake" = 1 ] && { udevadm control --reload-rules 2> /dev/null || true; }
echo "QS Launcher installed to $prefix (session: $sessions/qs-launcher.desktop)."
echo "Pick \"QS Launcher\" on the login screen, or boot straight into it with: sudo qs-launcher-setup"
