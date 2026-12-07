#!/bin/sh
# Builds QS Launcher's Linux packages into dist/ (docs/LINUX.md §9):
#
#   scripts/linux/package.sh tarball   # qs-launcher-<version>-x86_64.tar.gz, for any distro (install.sh)
#   scripts/linux/package.sh arch      # an Arch package (CachyOS, EndeavourOS, ...), needs makepkg
#   scripts/linux/package.sh rpm       # a Fedora package (Nobara, ...), needs rpmbuild
#
# The packages build from the last commit (git archive), the tarball from the working tree.
set -eu
cd "$(dirname "$0")/../.."
top=$PWD
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
mkdir -p dist

source_archive() {
  git -c safe.directory="$top" archive --format=tar.gz --prefix="quickswitch-$version/" \
    -o "dist/quickswitch-$version.tar.gz" HEAD
}

case ${1:-} in
  tarball)
    cargo build --release --locked -p qs-launcher -p qs-touchpad
    name=qs-launcher-$version-$(uname -m)
    rm -rf "dist/$name"
    mkdir -p "dist/$name"
    cp target/release/QSLauncher target/release/libqs_touchpad.so bins/qs-launcher/assets/qs-icons.LICENSE.txt "dist/$name/"
    for f in install.sh qs-launcher-session qs-launcher-setup qs-launcher.desktop qs-wake-device 99-qs-launcher-wake.rules; do
      cp "scripts/linux/$f" "dist/$name/"
    done
    cat > "dist/$name/README.txt" << TXT
QS Launcher $version: a console-like controller launcher with Quick Resume, in a gamescope session.

  sudo ./install.sh          install to /usr/local (--help for options)
  sudo qs-launcher-setup     boot straight into it (sudo qs-launcher-setup --off to undo)
  sudo qs-launcher-setup --boot-menu
                             or: a QuickSwitch entry in the boot menu (Limine)
  sudo ./install.sh --uninstall

Needs gamescope and PipeWire (wireplumber); umu-launcher is recommended for Windows games.
More: https://github.com/zentros/quickswitch/blob/main/docs/LINUX.md
TXT
    tar -C dist -czf "dist/$name.tar.gz" "$name"
    echo "dist/$name.tar.gz"
    ;;
  arch)
    source_archive
    rm -rf dist/arch
    mkdir -p dist/arch
    sed "s/^pkgver=.*/pkgver=$version/" packaging/arch/PKGBUILD > dist/arch/PKGBUILD
    cp packaging/arch/qs-launcher.install "dist/quickswitch-$version.tar.gz" dist/arch/
    shift
    (cd dist/arch && makepkg -f "$@")
    ls dist/arch/*.pkg.tar.*
    ;;
  rpm)
    source_archive
    rm -rf dist/rpm
    rpmbuild -bb --define "_topdir $top/dist/rpm" --define "_sourcedir $top/dist" \
      --define "qs_version $version" packaging/fedora/qs-launcher.spec
    ls dist/rpm/RPMS/*/*.rpm
    ;;
  *)
    sed -n '2,/^set -eu/p' "$0" | sed '$d; s/^# \{0,1\}//'
    exit 2
    ;;
esac
