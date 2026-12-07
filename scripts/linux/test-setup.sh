#!/bin/sh
# CI: runs qs-launcher-setup against a fake root for each display manager it supports, and checks
# what it writes and that --off puts things back.  Usage: test-setup.sh <qs-launcher-setup> <user>
set -eu
setup=$1 user=$2
fail() { echo "FAIL ($dm): $*" >&2; exit 1; }
has() { grep -qF -- "$2" "$1" || { echo "--- $1:" >&2; cat "$1" >&2; fail "$1 lacks: $2"; }; }

fresh() {
  root=$(mktemp -d)
  mkdir -p "$root/usr/share/wayland-sessions" "$root/etc/systemd/system"
  printf '[Desktop Entry]\nName=QS Launcher\nExec=/usr/bin/qs-launcher-session\nType=Application\n' \
    > "$root/usr/share/wayland-sessions/qs-launcher.desktop"
  export QS_SETUP_ROOT=$root
}
run() { "$setup" --user "$user" --quiet "$@"; }

dm=sddm; fresh
ln -s /usr/lib/systemd/system/sddm.service "$root/etc/systemd/system/display-manager.service"
run
c=$root/etc/sddm.conf.d/zz-qs-launcher.conf
has "$c" "User=$user"; has "$c" "Session=qs-launcher.desktop"
run --off
[ ! -e "$c" ] || fail "--off left $c"
[ ! -e "$root/etc/qs-launcher" ] || fail "--off left its state"

dm=plasmalogin; fresh
printf '[Autologin]\nSession=plasma\n\n[Theme]\nCursorTheme=breeze\n' > "$root/etc/plasmalogin.conf"
ln -s /usr/lib/systemd/system/plasmalogin.service "$root/etc/systemd/system/display-manager.service"
run
c=$root/etc/plasmalogin.conf
has "$c" "User=$user"; has "$c" "Session=qs-launcher"; has "$c" "CursorTheme=breeze"
[ "$(sed -n '/^\[Autologin\]/,/^\[Theme/p' "$c" | grep -c '^\(User\|Session\|Relogin\)=')" = 3 ] ||
  fail "the autologin keys aren't in [Autologin]"
run # again: still remembers the session from before the first run
run --off
has "$c" "Session=plasma"; has "$c" "CursorTheme=breeze"
if grep -q '^\(User\|Relogin\)=' "$c"; then fail "--off left autologin keys"; fi

dm=gdm; fresh
mkdir -p "$root/etc/gdm" "$root/var/lib/AccountsService/users"
printf '[daemon]\n#AutomaticLoginEnable=True\nWaylandEnable=true\n\n[security]\n' > "$root/etc/gdm/custom.conf"
printf '[User]\nSession=gnome\nIcon=/x.png\n' > "$root/var/lib/AccountsService/users/$user"
run --dm gdm
has "$root/etc/gdm/custom.conf" "AutomaticLoginEnable=True"
has "$root/etc/gdm/custom.conf" "AutomaticLogin=$user"
has "$root/etc/gdm/custom.conf" "WaylandEnable=true"
has "$root/etc/gdm/custom.conf" "[security]"
[ "$(sed -n '/^\[daemon\]/,/^\[/p' "$root/etc/gdm/custom.conf" | grep -c '^AutomaticLogin')" = 2 ] ||
  fail "the autologin keys aren't in [daemon]"
has "$root/var/lib/AccountsService/users/$user" "Session=qs-launcher"
has "$root/var/lib/AccountsService/users/$user" "Icon=/x.png"
run --dm gdm # again: still remembers the session from before the first run
run --off
has "$root/etc/gdm/custom.conf" "AutomaticLoginEnable=False"
has "$root/var/lib/AccountsService/users/$user" "Session=gnome"

dm=lightdm; fresh
ln -s /usr/lib/systemd/system/lightdm.service "$root/etc/systemd/system/display-manager.service"
run
has "$root/etc/lightdm/lightdm.conf.d/50-qs-launcher.conf" "autologin-session=qs-launcher"
run --off
[ ! -e "$root/etc/lightdm/lightdm.conf.d/50-qs-launcher.conf" ] || fail "--off left the LightDM file"

dm=greetd; fresh
mkdir -p "$root/etc/greetd"
printf '[terminal]\nvt = 1\n\n[default_session]\ncommand = "tuigreet"\nuser = "greeter"\n' > "$root/etc/greetd/config.toml"
ln -s /usr/lib/systemd/system/greetd.service "$root/etc/systemd/system/display-manager.service"
run
has "$root/etc/greetd/config.toml" '[initial_session]'
has "$root/etc/greetd/config.toml" 'command="/usr/bin/qs-launcher-session"'
has "$root/etc/greetd/config.toml" "user=\"$user\""
has "$root/etc/greetd/config.toml" 'command = "tuigreet"'
run --off
if grep -q initial_session "$root/etc/greetd/config.toml"; then fail "--off left [initial_session]"; fi
has "$root/etc/greetd/config.toml" 'user = "greeter"'

dm=getty; fresh # no display manager
run
has "$root/etc/systemd/system/getty@tty1.service.d/qs-launcher.conf" "--autologin $user %I"
# systemd unescapes \\u to agetty's \u (the user's name in the login prompt).
[ "$(grep -o -- '-- [^"]*' "$root/etc/systemd/system/getty@tty1.service.d/qs-launcher.conf")" = '-- \\u' ] ||
  fail "agetty's login option isn't escaped for systemd"
has "$root/etc/profile.d/qs-launcher.sh" "/usr/bin/qs-launcher-session"
sh -n "$root/etc/profile.d/qs-launcher.sh" || fail "the profile script doesn't parse"
run --off
[ ! -e "$root/etc/profile.d/qs-launcher.sh" ] || fail "--off left the profile script"

dm=switch; fresh # from one display manager to another undoes the first
ln -s /usr/lib/systemd/system/sddm.service "$root/etc/systemd/system/display-manager.service"
run
run --dm lightdm
[ ! -e "$root/etc/sddm.conf.d/zz-qs-launcher.conf" ] || fail "switching left SDDM's file"

dm=unknown; fresh
ln -s /usr/lib/systemd/system/xdm.service "$root/etc/systemd/system/display-manager.service"
if run 2> /dev/null; then fail "set up an unknown display manager"; fi
rm -f "$root/usr/share/wayland-sessions/qs-launcher.desktop"
if run --dm sddm 2> /dev/null; then fail "set up autologin without the session installed"; fi

echo "qs-launcher-setup: ok"
