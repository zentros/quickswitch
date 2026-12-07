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

dm=boot-menu; fresh # a boot menu entry (Limine), and autologin only on boots from it
mkdir -p "$root/boot" "$root/etc/boot/hooks/post.d" "$root/proc"
echo 0123abcd > "$root/etc/machine-id"
printf '[Autologin]\nSession=plasma\n' > "$root/etc/plasmalogin.conf"
ln -s /usr/lib/systemd/system/plasmalogin.service "$root/etc/systemd/system/display-manager.service"
cat > "$root/boot/limine.conf" << 'EOF'
timeout: 5
default_entry: 2

/+CachyOS
    comment: machine-id=0123abcd order-priority=50
    //linux-cachyos
        comment: kernel-id=linux-cachyos
        protocol: linux
        kernel_path: boot():/0123abcd/linux-cachyos/vmlinuz-linux-cachyos
        kernel_cmdline: quiet rw root=UUID=42
        module_path: boot():/0123abcd/linux-cachyos/initramfs-linux-cachyos
    //linux-cachyos-lts
        comment: kernel-id=linux-cachyos-lts
        protocol: linux
        kernel_path: boot():/0123abcd/linux-cachyos-lts/vmlinuz-linux-cachyos-lts
        kernel_cmdline: quiet rw root=UUID=42
        module_path: boot():/0123abcd/linux-cachyos-lts/initramfs-linux-cachyos-lts
    //Snapshots

/Windows
    protocol: efi
    path: boot():/EFI/Microsoft/Boot/bootmgfw.efi
EOF
cp "$root/boot/limine.conf" "$root/original.conf"
c=$root/boot/limine.conf
run --boot-menu
has "$c" '/QuickSwitch'
has "$c" 'kernel_cmdline: quiet rw root=UUID=42 qs.launcher'
has "$c" 'kernel_path: boot():/0123abcd/linux-cachyos/vmlinuz-linux-cachyos'
has "$c" 'module_path: boot():/0123abcd/linux-cachyos/initramfs-linux-cachyos'
[ "$(grep -cF 'qs.launcher' "$c")" = 1 ] || fail "qs.launcher isn't on exactly one entry"
if grep -q 'lts.*qs.launcher\|qs.launcher.*lts' "$c"; then fail "took the wrong kernel"; fi
[ "$(tail -n 6 "$c" | head -n 1)" = '/QuickSwitch' ] || fail "the entry isn't last"
head -n "$(wc -l < "$root/original.conf")" "$c" | cmp -s - "$root/original.conf" || fail "changed the other entries"
[ -x "$root/etc/boot/hooks/post.d/80-qs-launcher-entry" ] || fail "no limine-entry-tool hook"
has "$root/etc/systemd/system/qs-launcher-boot.service" "--at-boot"
has "$root/etc/systemd/system/qs-launcher-boot.service" "Before=display-manager.service"
[ -L "$root/etc/systemd/system/graphical.target.wants/qs-launcher-boot.service" ] || fail "the boot service isn't enabled"
if grep -q '^User=' "$root/etc/plasmalogin.conf"; then fail "--boot-menu left autologin always on"; fi
run --boot-menu # again: still one entry
[ "$(grep -c '^/QuickSwitch' "$c")" = 1 ] || fail "a second run added a second entry"

# A kernel update: limine-entry-tool writes its entries again, then runs the hook.
sed -i 's|/0123abcd/linux-cachyos/|/0123abcd/linux-cachyos-new/|' "$c"
"$setup" --limine-entry --quiet
[ "$(grep -c '^/QuickSwitch' "$c")" = 1 ] || fail "the hook added a second entry"
[ "$(grep -c 'linux-cachyos-new' "$c")" = 4 ] || fail "the hook didn't follow the new kernel"
sed -i 's|linux-cachyos-new/|linux-cachyos/|' "$c"
"$setup" --limine-entry --quiet

# Booting: the QuickSwitch entry signs in to QS Launcher, any other to the login screen.
echo 'quiet rw root=UUID=42 qs.launcher' > "$root/proc/cmdline"
"$setup" --at-boot --quiet
has "$root/etc/plasmalogin.conf" "User=$user"; has "$root/etc/plasmalogin.conf" "Session=qs-launcher"
echo 'quiet rw root=UUID=42' > "$root/proc/cmdline"
"$setup" --at-boot --quiet
if grep -q '^User=' "$root/etc/plasmalogin.conf"; then fail "a desktop boot still signs in"; fi
has "$root/etc/plasmalogin.conf" "Session=plasma"

run --off
cmp -s "$c" "$root/original.conf" || { diff "$root/original.conf" "$c" >&2; fail "--off didn't put limine.conf back"; }
[ ! -e "$root/etc/systemd/system/qs-launcher-boot.service" ] || fail "--off left the boot service"
[ ! -e "$root/etc/systemd/system/graphical.target.wants/qs-launcher-boot.service" ] || fail "--off left it enabled"
[ ! -e "$root/etc/boot/hooks/post.d/80-qs-launcher-entry" ] || fail "--off left the hook"
[ ! -e "$root/etc/qs-launcher" ] || fail "--off left its state"
"$setup" --at-boot --quiet # the service is gone: does nothing
run --boot-menu
run # always booting into it takes the entry out again
cmp -s "$c" "$root/original.conf" || fail "plain setup kept the boot menu entry"
has "$root/etc/plasmalogin.conf" "User=$user"
run --off
# limine.conf as CachyOS writes it: the machine id on the line before the entry, snapshots (one
# named after us), and an entry whose options aren't indented, last.
cat > "$c" << 'EOF'
timeout: 5
default_entry: 2
remember_last_entry: yes
wallpaper: boot():/limine-splash.png

comment: machine-id=0123abcd
/+CachyOS
  //linux-cachyos
  ### This kernel entry is auto-generated by limine-entry-tool
  comment: Kernel version: 7.3.8-1-cachyos
  comment: kernel-id=linux-cachyos 
  protocol: linux
  module_path: boot():/0123abcd/linux-cachyos/initramfs#368a
  path: boot():/0123abcd/linux-cachyos/vmlinuz#f2a0
  cmdline: quiet rw rootflags=subvol=/@ root=UUID=42

  //linux-cachyos-lts
  comment: kernel-id=linux-cachyos-lts 
  protocol: linux
  module_path: boot():/0123abcd/linux-cachyos-lts/initramfs#75c1
  path: boot():/0123abcd/linux-cachyos-lts/vmlinuz#8cfd
  cmdline: quiet rw rootflags=subvol=/@ root=UUID=42

     //Snapshots
     comment: 1 snapshots
     ///26 │ 2026-12-07 23:39:40
     comment: qs-launcher
     ////linux-cachyos
     protocol: linux
     path: boot():/0123abcd/limine_history/vmlinuz_sha256_41#f2a0
     cmdline: quiet rw rootflags=subvol=/@/.snapshots/26/snapshot root=UUID=42

/+Other systems and bootloaders
//Windows Boot Manager
        protocol: efi_chainload
        image_path: guid(84EC9F52):/efi/Microsoft/Boot/bootmgfw.efi
/EFI fallback
### This EFI entry is auto-generated by limine-entry-tool
comment: Default EFI loader
protocol: efi
path: boot():/EFI/BOOT/BOOTX64.EFI
EOF
cp "$c" "$root/original.conf"
run --boot-menu
[ "$(tail -n 6 "$c")" = "/QuickSwitch
    comment: QS Launcher (qs-launcher-setup --boot-menu): the first kernel, signed in to QS Launcher
    protocol: linux
    module_path: boot():/0123abcd/linux-cachyos/initramfs#368a
    path: boot():/0123abcd/linux-cachyos/vmlinuz#f2a0
    cmdline: quiet rw rootflags=subvol=/@ root=UUID=42 qs.launcher" ] || { tail -n 8 "$c" >&2; fail "wrong entry from CachyOS's limine.conf"; }
head -n "$(wc -l < "$root/original.conf")" "$c" | cmp -s - "$root/original.conf" || fail "changed CachyOS's entries"
"$setup" --limine-entry --quiet
[ "$(grep -c '^/QuickSwitch' "$c")" = 1 ] || fail "the hook added a second entry (CachyOS layout)"
run --off
cmp -s "$c" "$root/original.conf" || fail "--off didn't put CachyOS's limine.conf back"
mv "$c" "$root/elsewhere"
if run --boot-menu 2> /dev/null; then fail "--boot-menu without Limine"; fi
sed '/machine-id/d' "$root/elsewhere" > "$c"
if run --boot-menu 2> /dev/null; then fail "--boot-menu without the system's entry"; fi
[ ! -e "$root/etc/qs-launcher/boot-menu" ] || fail "a failed --boot-menu left its state"

dm=unknown; fresh
ln -s /usr/lib/systemd/system/xdm.service "$root/etc/systemd/system/display-manager.service"
if run 2> /dev/null; then fail "set up an unknown display manager"; fi
rm -f "$root/usr/share/wayland-sessions/qs-launcher.desktop"
if run --dm sddm 2> /dev/null; then fail "set up autologin without the session installed"; fi

echo "qs-launcher-setup: ok"
