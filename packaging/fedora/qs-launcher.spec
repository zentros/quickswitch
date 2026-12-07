# QS Launcher for Fedora and its derivatives. Build it with scripts/linux/package.sh rpm.
%global debug_package %{nil}

Name:           qs-launcher
Version:        %{?qs_version}%{!?qs_version:0.0.1}
Release:        1%{?dist}
Summary:        Console-like controller game launcher with Quick Resume, in a gamescope session
License:        LicenseRef-QuickSwitch AND MIT
URL:            https://github.com/zentros/quickswitch
Source0:        quickswitch-%{version}.tar.gz
ExclusiveArch:  x86_64

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  systemd-devel
Requires:       gamescope
Requires:       wireplumber
Requires:       systemd
Requires:       libglvnd-egl
Requires:       libxkbcommon
Requires:       libwayland-client
Requires:       libX11
Requires:       libXcursor
Requires:       libXi
Requires:       libXrandr
Recommends:     umu-launcher
Suggests:       gamemode
Suggests:       mangohud
Suggests:       steam

%description
QS Launcher is a full-screen launcher driven by a controller, like a game console's home
screen, with Quick Resume: games are paused and moved out of RAM, and resumed later where they
were. It runs as its own gamescope session, and runs Windows games with Proton or Wine.

%prep
%autosetup -n quickswitch-%{version}

%build
cargo build --release --locked -p qs-launcher -p qs-touchpad

%install
sh scripts/linux/install.sh --prefix %{_prefix} --destdir %{buildroot} --bin target/release/QSLauncher --touchpad target/release/libqs_touchpad.so --no-setcap

%post
udevadm control --reload-rules >/dev/null 2>&1 || :

%preun
if [ "$1" -eq 0 ]; then
  %{_bindir}/qs-launcher-setup --off --quiet || :
fi

%files
%caps(cap_sys_nice=ep) %{_bindir}/QSLauncher
%{_bindir}/qs-launcher-session
%{_bindir}/qs-launcher-setup
%{_bindir}/qs-wake-device
%{_prefix}/lib/qs-launcher/libqs_touchpad.so
%{_datadir}/wayland-sessions/qs-launcher.desktop
/usr/lib/udev/rules.d/99-qs-launcher-wake.rules
%license %{_datadir}/licenses/qs-launcher/qs-icons.LICENSE.txt
