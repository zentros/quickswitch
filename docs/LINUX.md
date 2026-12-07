# QS Launcher on Linux: plan

Goal: a Linux gaming box that boots straight into QS Launcher inside gamescope, looks and behaves
**identically** to the Windows launcher, freezes games for Quick Resume, and runs Windows games
through Proton or Wine **picked per game from inside the launcher**, with no Steam client, Lutris or
Heroic window needed to set anything up.

Status (2026-12-07): phases 1 to 5 are done. The launcher and engine build and run on Linux, read
Steam, Lutris and Heroic libraries, and Home and Library render the same as on Windows (CI renders
them on Linux; with the same fonts they match the Windows rendering to within rounding, outside the
header's clock, memory and battery). Controllers and the controller mouse work. The launcher runs
as the main app of a gamescope session: CI boots it in a real (headless) gamescope 3.17 and drives
it with a virtual controller through starting a game, the Guide panel, going back in, a second
game, switching between them and closing one, and through a launcher crash with a game paused.
Frozen games move to swap. Not tried yet on real hardware. Audio, brightness,
battery and power are still placeholders (phase 7). Lutris and Heroic games start through their
own launchers until phase 6.

## 1. Rules

1. **One UI.** `ui.rs`, `art.rs` and the layout, colours, animations, sounds, wording, hints and
   screens are shared and unchanged. No `#[cfg]` inside painting code. Linux only swaps what sits
   *under* the UI: windows, audio, display, controller, processes and the library sources.
2. **Same fonts.** The launcher looks identical only with the same typefaces (Segoe UI Variable and
   Segoe Fluent Icons). Microsoft doesn't allow redistributing them, so the order is:
   1. the user's own copies, found automatically on a Windows partition on the same machine
      (`/Windows/Fonts`) or dropped into `~/.local/share/qs-launcher/fonts`;
   2. fallback: **Selawik** (Microsoft's open, metric-compatible Segoe UI stand-in, OFL) and
      **Fluent UI System Icons** (MIT) mapped to the same icon code points. The layout stays the
      same because the metrics match; letter shapes differ slightly.
   Setup offers to copy the fonts once if it finds a Windows install.
3. **Every step is CI-checked.** Each phase lands with Linux tests that run in the existing
   `ubuntu-24.04` job (a nested headless gamescope where a phase needs one).

## 2. Architecture change: a platform layer for the launcher

Built in phase 1: the launcher and engine call the OS only through `os`, an alias for
`qs_platform_windows` or `qs_platform_linux`. Both crates have the same modules with the same
functions and types (`desktop`, `system`, `shell`, `gamepad`, `pointer`, `audio`, `display`,
`battery`, and `Backend`), so no shared file has a `#[cfg]` for the platform. The engine's
Windows-only files (`autostart`, `instance`, `notify`, `cover`) have Linux versions in
`crates/qs-engine/src/linux/`, and the IPC pipe is a Unix socket on Linux.

| Module          | Windows (today's code, moved)              | Linux (new)                                        |
|-----------------|--------------------------------------------|----------------------------------------------------|
| `desktop`       | foreground, focus, top/visible windows, exe of pid, taskbar | gamescope focus via X11 atoms (§3); EWMH on an X11 desktop |
| `Audio`         | IPolicyConfig, IAudioEndpointVolume        | PipeWire / `wpctl` (default sink, volume, mute)    |
| `Display`       | gamma-ramp brightness                      | backlight via `brightnessctl` on a laptop panel; on a TV, a gamma/colour adjustment applied by gamescope (to be confirmed in phase 7) |
| `gamepad`       | XInput                                     | gilrs: evdev with SDL's controller database (Xbox, DualSense, Switch...) |
| `pointer`       | SendInput mouse, touch keyboard            | `uinput` virtual mouse; Onboard as the keyboard on a desktop; inside gamescope the launcher's own keyboard (phase 4) |
| `Battery`       | Bluetooth device property                  | UPower (`org.freedesktop.UPower`, gaming-input devices) |
| `Power`         | Modern Standby sleep, power-off resume     | `systemctl suspend`; Wake-on-Bluetooth via BlueZ   |
| `Notify`        | toast                                      | the launcher's own in-UI toast (gamescope has no notification daemon) |
| `Clock`         | GetLocalTime                               | `chrono::Local`                                    |
| `Downloads`     | steam.exe write counter                    | `/proc/<steam>/io` `write_bytes`                   |

`qs-engine` gets the same split (it is `cfg(windows)` only today): sessions, the store, the IPC
server and screenshots become cross-platform; the `Backend` is `LinuxBackend`.

`eframe` runs as an X11 client (Xwayland inside gamescope) with the `glow` renderer, as on Windows.

## 3. The gamescope session

The launcher takes Steam's place in a gamescope "embedded" session:

- **Session entry.** `scripts/linux/qs-launcher.desktop` (a session for the display manager) runs
  `scripts/linux/qs-launcher-session`: `gamescope -e -- QSLauncher`, with extra gamescope options
  from `~/.config/qs-launcher/gamescope.conf`. One Xwayland: the launcher and every game share it.
  Its size is the display's own resolution (read from `/sys/class/drm`, an external display before
  the built-in panel) unless `gamescope.conf` sets one: gamescope's default is 1280x720, where games
  set to the display's resolution draw into a corner (Red Dead Redemption 2 used a quarter of a
  1080p laptop screen). Everything gamescope, the launcher and the games print goes to
  `~/.local/state/qs-launcher/session.log` (the session before: `session.log.old`).
  Autologin into the session gives a console-like boot, or a boot menu entry of its own (§9).
  "Return to desktop" ends the session (the display manager then offers the desktop): the launcher
  exits and tells the session script, which ends gamescope after a second, since gamescope can
  take half a minute to shut down, or crash, on a black screen (seen with NVIDIA on a laptop). A
  crashed launcher is started again.
- **Tap to click.** Inside the session gamescope reads the touchpad through libinput and never
  changes its settings, so tapping stays off (libinput's default for a touchpad with buttons).
  `crates/qs-touchpad` builds `libqs_touchpad.so`, which the session script preloads into
  gamescope only: it wraps `libinput_get_event` and turns tapping on for every device that can
  tap (one finger left, two right, three middle, tap and drag), like Windows and the desktops.
- **Focus.** gamescope lists the windows it can show on the root window
  (`GAMESCOPE_FOCUSABLE_WINDOWS`: window, app id, pid) and the one it shows
  (`GAMESCOPE_FOCUSED_WINDOW`), and takes orders the way Steam gives them:
  `GAMESCOPECTRL_BASELAYER_WINDOW` (the window to show) and `GAMESCOPECTRL_BASELAYER_APPID` (app ids
  to fall back on). The launcher tags every window's `STEAM_GAME`: its own with its app id
  (`0x51530000`), a Steam game's with its Steam app id (as gamescope does, from the
  `reaper SteamLaunch AppId=<id>` it runs under: a different tag would clash with gamescope's),
  every other window with its process id. Showing a game sets that game's window
  with the launcher as the fallback, so a game that closes uncovers Home, never a black screen.
  The Guide panel needs no overlay: the game is frozen first, then the launcher is shown with the
  game's last frame (read from its X window) behind the panel, exactly as on Windows.
- **On-screen keyboard.** Nothing can be shown over a game inside gamescope except gamescope's own
  overlays, so in controller-mouse mode Y brings up the launcher's own keyboard (the one the
  Library search uses) over the window in front; Done types the text into that window through a
  virtual keyboard (`/dev/uinput`, like the controller mouse).
- **Freeze inside gamescope.** Freezing a game's cgroup stops its frames; the launcher takes the
  game's last frame, freezes it and comes up in front with that frame behind it. Thaw is the
  reverse.
- **Every game in its own scope.** Games are started by the launcher with
  `systemd-run --user --scope --unit=qs-game-…`, so they are frozen as one unit, children and
  daemons (wineserver) included, and their memory is charged to that scope: `memory.reclaim` moves
  all of it to swap (CI: a 175 MB game down to 7 MB in 0.14 s). Memory stays charged where it was
  allocated, so a game started by another program (Steam) and moved into a scope later is paged
  out process by process with `process_madvise` instead, which needs `CAP_SYS_NICE` (§7).
- **Surviving a launcher crash.** The session script restarts the launcher inside the same
  gamescope, so paused games keep their display; the engine finds them frozen where they were
  (CI kills the launcher with a game paused, restarts it and resumes the game).
- **Power off and keep your games** works as on Windows: every game is frozen, then the PC
  hibernates (`systemctl hibernate`; needs swap at least the size of RAM and hibernation set up by
  the distro). A plain reboot loses running games, as on Windows.

## 4. Library on Linux

| Source               | Installed games                                  | Owned, not installed                 |
|----------------------|--------------------------------------------------|--------------------------------------|
| Steam (native or Flatpak) | `~/.steam/steam/steamapps/*.acf`, `libraryfolders.vdf` (same parsers) | `localconfig.vdf` (same as Windows) |
| Lutris               | `~/.local/share/lutris/pga.db` (SQLite: name, slug, runner, directory) | – |
| Heroic               | `~/.config/heroic/` GOG/Epic/Amazon JSON          | Heroic's library cache              |
| Added by hand        | `library.toml` (Settings → Add a game, §5)       | –                                    |

Art: Steam's library cache on disk, as today; SteamGridDB lookup for non-Steam games when the user
adds an API key (optional).

Steam installs keep working as on Windows: `steam://install/<id>` with the Steam client hidden, and
progress from the manifests plus `/proc/<steam>/io`.

## 5. Native Proton and Wine, picked per game

This is the Linux-only feature: run any Windows game **without** opening Steam, Lutris or Heroic.

**Runners the launcher finds** (all shown in one list, newest first):
- Proton builds Steam installed: `steamapps/common/Proton*`, in every Steam library
- Custom Proton: `compatibilitytools.d/*` (GE-Proton, CachyOS Proton, ...)
- Lutris Wine runners: `~/.local/share/lutris/runners/wine/*`
- Heroic's Proton and Wine: `~/.config/heroic/tools/{proton,wine}/*`
- System Wine (`wine` on PATH)
- Runners the launcher downloaded itself: `~/.local/share/qs-launcher/runners/*`

**Which runner a game gets:** the one picked for it in QS Launcher, else its store's (Lutris,
Heroic), else the default from Settings, else the newest GE-Proton.

**Run engine.** Proton runs through **umu** (`umu-run`, next to the launcher or on PATH) when it is
installed, which supplies the Steam Linux Runtime container and protonfixes without the Steam
client: `GAMEID=umu-<id> PROTONPATH=<runner> WINEPREFIX=<prefix> umu-run game.exe`. Without umu,
Proton's own script runs it (`proton run`, with the `STEAM_COMPAT_*` variables). Plain Wine runners
run directly with `WINEPREFIX`. Each game gets its own prefix under
`~/.local/share/qs-launcher/prefixes/<game>`; Lutris and Heroic games keep their store's prefix, so
saves stay where they were. Every game runs in its own `systemd-run --user --scope`, so Quick
Resume freezes wineserver with it.

**In the launcher (same look as every other panel):**
- Game options → **Compatibility**: the runner (left/right, with the store's or default shown when
  none is picked) and switches for DXVK/VKD3D, Esync/Fsync, FSR, MangoHud and gamemode. Saved per
  game in `games.toml`.
- Settings → **Compatibility tools**: download the newest GE-Proton or Wine-GE from their GitHub
  releases (checked against the release's sha512 sum), with the same progress bar and "Ready"
  notification as Steam installs; remove downloaded builds; pick the default runner. GE-Proton goes
  into Steam's `compatibilitytools.d` when Steam is installed, so Steam can use it too.
- Settings → **Add a game** (Windows and Linux): pick a program with the controller file browser
  and type its name; it goes into `library.toml`. An installer (`setup*.exe`, `install*.exe`) runs
  first, on Linux in the game's own prefix; back on Guide, the browser opens in the prefix's
  Program Files to pick the game's program.
- **Steam games:** the picker lists only the Proton builds Steam can use, and writes Steam's per-game
  compatibility tool (`config.vdf` → `CompatToolMapping`). Steam rewrites that file while it runs,
  so the launcher closes Steam first (`steam://exit`), keeps a one-time backup
  (`config.vdf.qs-backup`), and Steam starts again with the game.
- **Lutris and Heroic games** (GOG, Epic, Amazon, sideloaded): launching does not open the store.
  The launcher reads the game's setup (Lutris's game YAML; Heroic's per-game config and GOG's
  `goggame-<id>.info`) for its exe, arguments, prefix, runner and environment, and runs it itself.
  A runner picked here overrides the store's for launches from QS; the store's config is not
  touched. Epic and Amazon games that need their launcher's login still go through Heroic.

**Done** (phase 6). Unit-tested on every system; CI runs a Windows test program with Wine inside
the headless gamescope session. Not yet tried on real hardware: Steam's Proton switch, runner
downloads, and Lutris/Heroic games started directly.
`QS_PREVIEW_SCREEN=compat|tools|files` render the pages (CI's `preview-linux-*.png`).

## 5a. Game options (Windows and Linux)

Part of phase 6, and shipped on **both** systems: the same pop-up, same look, same wording.

**Opening it.** With the focus on a game tile (Home's Quick picks or Resume row, or the Library
grid), **Menu** (≡) opens the game's options, as on an Xbox. Menu keeps its current job everywhere
else (the power menu on Home's header, Settings from the Library header); the hint bar shows
"≡ Options" on game tiles. A mouse right-click on a tile opens it too.

**What it holds** (only the items that apply to that game are shown):

| Item | What it does |
|------|--------------|
| Play / Resume | Same as A |
| Favourite / Remove from favourites | A star on the tile; favourites come first in Quick picks, and the Library gets a **Favourites** filter |
| Close game | When the game is running or paused (same as X today) |
| Compatibility (**Linux only**) | The runner picker and switches above |
| Launch arguments | Extra arguments for the game, typed with the on-screen keyboard (or a real one). Added after the exe's own; Steam games start through `steam://run/<id>//<args>/`, so Steam's own launch options aren't touched |
| Verify files | Steam games (`steam://validate/<id>`): Steam checks and repairs the install, with the controller driving the mouse until Guide |
| Hide from library | Takes it off Home and the Library; the Library's **Hidden** filter lists hidden games to unhide them |
| Uninstall | Steam games: Steam's own dialog (`steam://uninstall/<id>`), with the controller driving the mouse as for installs; other stores: a note to uninstall there. Games added by hand (Settings → Add a game, or `library.toml`): removed from the list after a second press to confirm. The launcher deletes no files: the game's folder and its Wine prefix (saves can live there) stay |
| Details line | Store, size on disk, last played, and on Linux the runner in use |

Favourites, hidden games and launch arguments are saved per game id in `games.toml` next to the
settings, so they survive library rescans and are the same on both systems.

**Done** (phase 6), with the Compatibility item on Linux.
`QS_PREVIEW_SCREEN=options` renders the pop-up (CI's `preview-linux-options.png`).

## 5b. Page tabs: Home and Library (Windows and Linux)

Part of phase 6, on **both** systems. Today Library opens with View and closes with B (or Guide
goes back to Home). Instead, the top of the screen shows which page you are on, and the bumpers
move between them, like an Xbox:

- **Tabs in the header**, after the QS Launcher name: **Home** and **Library**, the current one bright with
  a bar under it, the other dimmed; the LB and RB glyphs sit at either end, like the Library's
  filter row today. Same font, colours and spacing as the rest of the header.
- **LB** goes to the page on the left, **RB** to the page on the right; at either end they wrap
  around (with two pages, either bumper switches). The page slides in from that side, using the
  launcher's existing easing.
- **Library filters move to LT / RT** (Installed, All, Not installed, genres, and the new
  Favourites and Hidden), shown as "LT RT Filter" in the hint bar. View still changes the sort.
- **View no longer opens the Library**, and the hint bar shows "LB RB Pages" instead of
  "View Library". B on the Library still goes back to Home, as a shortcut; Guide over a game still
  opens the panel, and its Home item goes to the Home page.
- Each page keeps its own focus: going back to a page returns to the tile you left.
- Mouse: clicking a tab switches to it; keyboard: Page Up / Page Down as LB / RB, and Home / End
  as LT / RT.

## 5c. Quick settings on Linux (phase 7)

The same Settings and Guide-panel items as on Windows, backed by what every gaming distro
already runs. Nothing extra to install.

| Item | Windows | Linux |
|------|---------|-------|
| Sound output | Core Audio default endpoint | PipeWire: sinks read from `pw-dump` (JSON), the default set with `wpctl set-default` |
| Volume, mute | Endpoint volume | `wpctl get-volume` / `set-volume` / `set-mute` on `@DEFAULT_AUDIO_SINK@` |
| Muting a frozen game | Its audio sessions | Its PipeWire streams (`application.process.id` on the stream, or on its client for native PipeWire programs, in the game's scope), `wpctl set-mute` |
| Brightness | Gamma ramp on the launcher's monitor (works on TVs) | gamescope's `GAMESCOPE_SDR_INPUT_GAIN` root-window property (a float): gamescope scales every SDR picture, so it works on TVs too. Outside gamescope: not available, as on an HDR display on Windows |
| Controller battery | Bluetooth battery property | `/sys/class/power_supply/*` with `scope = Device` (Xbox, PlayStation, Switch drivers report there): `capacity`, or `capacity_level` mapped to a percentage; with several controllers, the emptiest |
| Sleep | `SetSuspendState`, then sleep/wake events | `systemctl suspend`; sleep/wake from logind's `PrepareForSleep` signal (`gdbus monitor`, which needs no root, unlike `busctl monitor`). The launcher holds a logind *delay* lock (`systemd-inhibit --mode=delay`) so "Freeze on sleep" freezes the games before the PC sleeps, then releases it; after wake it resumes them and takes the lock again |
| Controller wake | The controller's own driver | `scripts/linux/99-qs-launcher-wake.rules`: a udev rule that sets `power/wakeup = enabled` on USB controllers and Bluetooth adapters, so a button press wakes the PC (Bluetooth wake also needs the adapter to stay powered in suspend, which most do) |

Settings items with no Linux meaning are hidden there: "Switch to the QuickSwitch tray app" (Linux
has the `qs` command line instead) and "Stay behind games" (gamescope only ever shows one window).
"Start QS Launcher when I sign in" writes an XDG autostart entry, for a regular desktop; "Add or
hide games" opens `library.toml` with `xdg-open`; "Return to desktop" ends the session.

**Done** (phase 7). The parsers (pw-dump, wpctl, power_supply, gdbus) are unit-tested on every
system. CI runs PipeWire and WirePlumber with two null sinks and checks outputs, changing the
default, volume, mute and muting one program's stream; checks the launcher holds logind's delay
lock; sets the brightness inside the headless gamescope and reads the gain back; and runs the wake
script on a fake sysfs (`udevadm verify` checks the rule). Not yet tried on real hardware: the
picture actually dimming (gamescope applies the gain when it does colour management, on its DRM
backend), a real suspend, and waking with a controller.

## 6. Phases

Each phase ends with CI green on both systems and something you can try on the box.

| # | Phase | Done when |
|---|-------|-----------|
| 1 ✅ | Platform layer: move every Windows call in the launcher and engine behind `os`; Windows behaviour unchanged | Windows launcher works exactly as before; workspace builds for Linux with placeholder platform functions |
| 2 ✅ | Launcher runs on Linux in a desktop window: fonts (§1.2), clock, library from Steam/Lutris/Heroic, art | Home and Library render on Linux and match Windows screenshots pixel-for-pixel with the same fonts (CI screenshot diff) |
| 3 ✅ | Controller: gilrs gamepads (Guide = the Xbox/PS/Home button), controller mouse through `uinput`; on-screen keyboard: Onboard on a desktop, the launcher's own inside gamescope (moved to phase 4, it depends on gamescope's focus rules) | Full navigation with a controller, no mouse; CI drives a virtual Xbox pad and checks every button reaches the launcher |
| 4 ✅ | gamescope session: session files, `STEAM_GAME` focus, Guide panel, launch and switch games, the launcher's own on-screen keyboard | Boot into the launcher; start, switch between and return from games (CI runs the launcher in a headless gamescope and drives it with a virtual controller) |
| 5 ✅ | Quick Resume on Linux: freeze/evict/thaw inside gamescope, games in their own scopes, restore after a launcher crash, power off through hibernate | Two games frozen, resume either in seconds (CI: switch between two games, evict a 175 MB game to swap, resume after killing the launcher) |
| 6 ✅ | Native Proton/Wine: runner discovery, umu, prefixes, per-game picker, add-a-Windows-game, runner downloads; the game options pop-up (§5a) and the page tabs (§5b) on Windows and Linux | A non-Steam Windows game installs and runs from the launcher alone; on both systems Menu on a game opens its options (favourite, hide, uninstall, verify, launch arguments; compatibility on Linux), and LB / RB move between Home and Library, with the page shown in the header |
| 7 ✅ | Quick settings: PipeWire audio, brightness, battery, suspend and controller wake | Every Guide/Settings item that works on Windows works on Linux |
| 8 ✅ | Packaging: Flatpak-free tarball and an Arch/Fedora package; setup script for autologin + session (§9) | Fresh distro to launcher on boot following the README |

## 7. Your box: what helps

- **Distro:** CachyOS, Bazzite or Arch (recent kernel and Mesa, gamescope packaged). Bazzite ships
  a gamescope session already; `qs-launcher-setup` signs in to ours instead (§9).
- **Swap** at least the size of RAM (a swap file is fine) so frozen games can be moved out of RAM.
- **GPU:** AMD is smoothest under gamescope; NVIDIA works with the 560+ driver.
- QS Launcher has `CAP_SYS_NICE` (every install of §9 gives it): resume then loads a game's
  memory back ahead of time, and Steam games (which the launcher doesn't start itself) can be
  moved out of RAM. Without it both are skipped, and games still freeze and resume.
- **Hibernate** set up (most gaming distros ask during install) for "Power off and keep your games".

## 8. Open risks

- **Fonts:** exact look needs Segoe from your own Windows licence (§1.2).
- **Anti-cheat:** EAC/BattlEye games run in Proton only where the developer enabled it; freezing an
  online game may disconnect it, as on Windows.
- **Freezing Proton games:** wineserver and the game must sit in the same scope; covered by launching
  every game through the launcher (§3). Games started outside the launcher are frozen per process
  tree, as on Windows.
- **gamescope focus protocol** is Steam's, not a documented API, and can change between gamescope
  releases; it's pinned to a tested gamescope version and checked in CI.

## 9. Packaging (phase 8)

Three ways in, all built by `scripts/linux/package.sh` and in CI on every push:

| Package | For | Installs to | Built and checked in CI on |
|---|---|---|---|
| `qs-launcher-<version>-x86_64.tar.gz` with `install.sh` | any distro, Bazzite and other image-based ones included | `/usr/local` (`--prefix` to change) | Ubuntu 22.04 (older glibc, so the binary runs on older distros too) |
| Arch package (`packaging/arch/PKGBUILD`) | Arch, CachyOS, EndeavourOS | `/usr` | an Arch Linux container |
| RPM (`packaging/fedora/qs-launcher.spec`) | Fedora, Nobara | `/usr` | a Fedora container |

Each one installs:

- `QSLauncher` with `cap_sys_nice` (§7);
- `qs-launcher-session` and its session file `qs-launcher.desktop` in `wayland-sessions`. On
  image-based systems, where `/usr` is read-only, `install.sh` puts it in
  `/usr/local/share/wayland-sessions`, which SDDM and GDM read;
- the controller wake rule with `qs-wake-device` (§5c);
- `qs-launcher-setup`.

The packages depend on gamescope and wireplumber, and suggest umu-launcher, gamemode and MangoHud.
The packages are built from the last commit (`git archive`), the tarball from the working tree.
Removing a package, or `install.sh --uninstall`, also undoes `qs-launcher-setup`. Neither touches
the home folder (settings, `library.toml`, Wine prefixes).

**Booting into the launcher.** `sudo qs-launcher-setup` signs the user in automatically to the
QS Launcher session, through the display manager in use. It finds it from
`display-manager.service`, or takes `--dm`:

| Display manager | What it writes | "Return to desktop" leads to |
|---|---|---|
| SDDM (KDE, Bazzite) | `/etc/sddm.conf.d/zz-qs-launcher.conf` (`zz-` sorts last, so it wins over a distro's own autologin) | the login screen |
| Plasma Login (KDE from Plasma 6.6, CachyOS) | `User`, `Session` and `Relogin` in `[Autologin]` of `/etc/plasmalogin.conf` (it has no `conf.d`); the keys it replaced are put back | the login screen |
| GDM (GNOME, Fedora) | `AutomaticLogin` in `/etc/gdm/custom.conf` (or `gdm3`), and the user's session in AccountsService | the login screen |
| LightDM | `/etc/lightdm/lightdm.conf.d/50-qs-launcher.conf`, and the `autologin` group where there is one | the login screen |
| greetd | `[initial_session]` in `/etc/greetd/config.toml` (first sign-in after boot only) | the normal greeter |
| none | autologin on the first console (a `getty@tty1` drop-in) and `/etc/profile.d/qs-launcher.sh`, which starts the session from that console's login shell | a shell on that console |

**Or a boot menu entry.** `sudo qs-launcher-setup --boot-menu` leaves the normal boot as it was
(the login screen) and adds a "QuickSwitch" entry to the boot menu instead. Limine only for now
(CachyOS's default): the entry is the system's first kernel (from the entry limine-entry-tool
marks with the machine id) with `qs.launcher` added to its command line, written last in
`limine.conf` so the others keep their order. limine-entry-tool writes `limine.conf` again on
every kernel update, so a post-hook (`/etc/boot/hooks/post.d/80-qs-launcher-entry`) writes the
entry again after it, before the config is enrolled. `qs-launcher-boot.service` runs before the
display manager on every boot and signs in to QS Launcher (as above) only when the kernel command
line has `qs.launcher`; otherwise it turns that autologin off. `--off` takes all of it out and puts
`limine.conf` back as it was; plain `qs-launcher-setup` switches back to always booting into it.

It remembers what it changed in `/etc/qs-launcher/autologin` (and `boot-menu`). `--off` puts back what was there,
including the user's previous GDM or Plasma Login session, and switching to another display manager undoes the
first. It also warns about missing gamescope or `wpctl`, and swap smaller than RAM.

**Done (phase 8).** CI builds each package, installs it on its own system, checks the files, the
capability and the session file, sets up autologin and removes the package again. It also runs
`qs-launcher-setup` against a fake root for every display manager (`scripts/linux/test-setup.sh`).
On the Ubuntu runner it sets up autologin on the first console for real, and
`systemd-analyze verify` accepts the result. Not yet tried on a real PC: booting through each
display manager into the session, and Bazzite's read-only `/usr`.
