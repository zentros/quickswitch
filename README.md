<div align="center">

# QuickSwitch

**Xbox-style Quick Resume for PC games, and a console home screen to go with it.**

Pause any game mid-frame, switch to another one, come back hours later with no loading screen.
Written in Rust for Windows and Linux.

[![CI](https://github.com/zentros/quickswitch/actions/workflows/ci.yml/badge.svg)](https://github.com/zentros/quickswitch/actions/workflows/ci.yml)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?logo=windows&logoColor=white)
![Linux](https://img.shields.io/badge/Linux-gamescope%20session-FCC624?logo=linux&logoColor=black)
![Rust](https://img.shields.io/badge/Rust-2024-B7410E?logo=rust&logoColor=white)

<img src="docs/images/hero.jpg" alt="QS Launcher's Home screen" width="100%">

[Features](#features) · [Screenshots](#screenshots) · [How it works](#how-it-works) ·
[Install](#install) · [Using it](#using-quickswitch) · [QS Launcher](#qs-launcher) ·
[Linux](#qs-launcher-on-linux) · [Development](#development)

</div>

---

> **This is the `functionality-only` branch:** QuickSwitch without the launcher, as a background
> service next to Steam Big Picture. Install it and set up your games with
> [docs/FUNCTIONALITY-ONLY.md](docs/FUNCTIONALITY-ONLY.md); emergency thaw: `qs recover`. The rest
> of this README describes the launcher edition, which this branch still contains but doesn't
> need.

## Features

QuickSwitch comes as two apps that share one engine. Use whichever you like: starting one hands
over from the other, and frozen games stay frozen.

<table>
<tr>
<th width="50%">QuickSwitch: tray app</th>
<th width="50%">QS Launcher: console mode</th>
</tr>
<tr>
<td valign="top">

Sits in the tray while you play on the normal desktop.

- **Alt+F5** freezes the game you're playing, **Alt+F6** brings it back
- A window lists frozen games with the frame they stopped on
- Freezes games when the PC sleeps, and keeps them through a power-off
- Desktop shortcuts that start a game, or resume it if it's frozen

</td>
<td valign="top">

A full-screen, controller-first home screen, like a console's.

- Home and Library for Steam, Epic, GOG, Lutris, Heroic and your own games
- **Guide** pauses the game and opens a quick menu beside its last frame
- Quick settings: sound, volume, brightness, controller mouse, battery
- Runs as its own **gamescope session** on Linux, with Proton or Wine per game

</td>
</tr>
</table>

| | Windows | Linux |
|---|:---:|:---:|
| Freeze and resume games | ✅ | ✅ |
| Move frozen games out of RAM | ✅ pagefile | ✅ swap |
| Last-frame picture on resume | ✅ | ✅ |
| Freeze on sleep, keep games through power-off (hibernate) | ✅ | ✅ |
| QuickSwitch tray app | ✅ | — |
| QS Launcher | ✅ desktop app | ✅ gamescope session |
| Proton / Wine picked per game | — | ✅ |
| `qs` command-line tool | ✅ | ✅ |

> [!NOTE]
> **Status:** QuickSwitch is at milestone M1.5 on Windows and QS Launcher at L1, with the Linux
> session complete through packaging. Anti-cheat detection is next; see the
> [roadmap](docs/SPEC.md#11-roadmap).

## Screenshots

QS Launcher draws the same screens on Windows and Linux. These are rendered by CI on every push
from a sample library, with original cover art (`scripts/preview/`).

<table>
<tr>
<td width="50%"><img src="docs/images/home.jpg" alt="Home"><br><b>Home</b>: the selected game's art, Quick Resume and Quick picks. LB / RB switch pages.</td>
<td width="50%"><img src="docs/images/library.jpg" alt="Library"><br><b>Library</b>: every game, filtered with LT / RT, sorted with View, searched with Y.</td>
</tr>
<tr>
<td><img src="docs/images/options.jpg" alt="Game options"><br><b>Game options</b> (Menu): favourite, launch arguments, verify, hide, uninstall.</td>
<td><img src="docs/images/compat.jpg" alt="Compatibility"><br><b>Compatibility</b> (Linux): the game's Proton or Wine version and switches.</td>
</tr>
<tr>
<td><img src="docs/images/files.jpg" alt="Add a game"><br><b>Add a game</b>: pick any program, or a game's installer, with the controller.</td>
<td><img src="docs/images/tools.jpg" alt="Compatibility tools"><br><b>Compatibility tools</b> (Linux): download GE-Proton or Wine-GE, pick the default.</td>
</tr>
</table>

## How it works

A game is never closed to switch away from it: it's paused in place, its memory moves to disk
while it waits, and it's loaded back before it continues. Every step is written to a crash-safe
journal first, so if anything crashes, the next start resumes the game.

<p align="center"><img src="docs/images/lifecycle.svg" alt="A game's life: Playing, Frozen, On disk, Hibernated" width="100%"></p>

<p align="center"><img src="docs/images/freeze-resume.svg" alt="The steps of freezing and resuming, with the Windows and Linux tools for each" width="100%"></p>

<p align="center"><img src="docs/images/platform.svg" alt="Architecture: the apps, qs-engine, qs-library, qs-platform and the Windows and Linux backends" width="100%"></p>

<p align="center"><img src="docs/images/timings.svg" alt="Freeze 13 ms, move 313 MiB to disk 80 ms, resume 20 ms" width="100%"></p>

| Tier | What happens | Survives | Status |
|---|---|---|---|
| **T1 Freeze** | Every thread of the game's process tree is suspended; RAM and VRAM stay | Switching games | ✅ |
| **T2 Freeze + evict** | T1, then RAM goes to the pagefile or swap and is prefetched back on resume (default) | Switching games, low RAM | ✅ |
| **PO Power-off** | Freeze everything, then hibernate the PC | Power-off | ✅ |
| **T3 Capsule** | The game runs with forwarded GPU calls; process and GPU state saved to a file | Reboots | Planned (v2, Linux) |

## Install

### Windows

Needs [Rust](https://rustup.rs). From the repository folder:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

This builds both apps, installs them to `%LOCALAPPDATA%\Programs\QuickSwitch` (no admin needed),
adds Start menu entries for both and starts QuickSwitch in the tray. It starts with Windows; you
can turn that off in Settings.

### Linux

Each package installs QS Launcher, its gamescope session, and a rule that lets a controller wake
the PC. Requirements:

- `gamescope` and PipeWire (`wireplumber`); add `umu-launcher` for Windows games.
- **Swap at least the size of your RAM** (a swap file is fine). Paused games are moved there, and
  **Power off and keep my games** hibernates into it. `qs doctor` warns when swap is smaller.

| Distro | Install |
|---|---|
| **Arch, CachyOS, EndeavourOS** | `scripts/linux/package.sh arch -si` (needs `base-devel` and `rust`) |
| **Fedora, Nobara** | `scripts/linux/package.sh rpm`, then `sudo dnf install dist/rpm/RPMS/x86_64/qs-launcher-*.rpm` |
| **Any distro, Bazzite included** | Unpack `qs-launcher-<version>-x86_64.tar.gz` and run `sudo ./install.sh` (to `/usr/local`; `--uninstall` removes it) |

CI builds all three on every push: download them from a run's artifacts
(`qs-launcher-linux-tarball`, `qs-launcher-arch`, `qs-launcher-fedora`), or build the tarball with
`scripts/linux/package.sh tarball`.

Then, to boot straight into the launcher like a console:

```sh
sudo qs-launcher-setup         # sudo qs-launcher-setup --off to undo
```

<p align="center"><img src="docs/images/linux-boot.svg" alt="Boot: PC turns on, display manager, gamescope, QS Launcher, your game" width="100%"></p>

Without a display manager, `qs-launcher-setup` signs you in on the first console and starts the
session from there. Without `qs-launcher-setup`, pick **QS Launcher** on the login screen.

## Using QuickSwitch

| To… | Do this |
|---|---|
| Freeze the game you're playing | **Alt+F5** |
| Resume the game you froze last | **Alt+F6** |
| See frozen games; resume, pin or quit one | Click the tray icon (or Alt+F5 on the desktop). The badge counts frozen games. |
| Resume a specific game | **Resume** in the window, or double-click its QuickSwitch desktop shortcut |
| Turn off the PC without losing your games | **Power off and keep my games** (window or tray menu) |
| Change shortcuts or behaviour | Window → **Settings** |

**What happens automatically**

- **Last frame.** Each frozen game's card shows the picture it was frozen on. On resume that
  picture covers the window until the game is back, so there's no black flash.
- **Sound.** Frozen games are muted, so a paused game can't buzz or loop; the sound comes back on
  resume.
- **Sleep.** When the PC goes to sleep, the game you're playing is frozen, and it's resumed when
  the PC wakes up.
- **Memory.** When RAM gets tight, frozen games still in RAM are moved to disk. When RAM and the
  pagefile are nearly full, QuickSwitch offers to close the oldest frozen game. It always asks and
  never picks a **pinned** game. Starting a game from a QuickSwitch shortcut asks first too.
- **Notifications** confirm freezes and resumes. Windows hides them while you play full screen.

**Power off and keep your games.** This freezes every game and **hibernates** the PC (Windows
saves all of memory to disk). Turn it on again and your games are frozen where you left them;
resume them from QuickSwitch. It needs hibernate turned on: if it's off, **Settings → Turn on
hibernate** does it (Windows asks for admin permission). A Windows Update restart still loses
frozen games.

**Resume from a desktop shortcut.** Freeze the game once, then click **Desktop shortcut** in
QuickSwitch. Double-clicking that shortcut starts the game, or resumes it if it's frozen.

> [!WARNING]
> **Don't freeze online games or games with anti-cheat** (Valorant, Fortnite, Apex, CoD, anything
> with EasyAntiCheat or BattlEye). Online games will disconnect, and anti-cheat might treat it as
> tampering.

<details>
<summary><b>Good to know</b></summary>

- **Steam and other launchers keep showing a frozen game as Running.** It's paused, not closed,
  and launchers watch the game's own process. **Don't press Steam's STOP** on a frozen game,
  because that ends it. Resume it from QuickSwitch instead.
- Use **borderless or windowed** mode. Exclusive full screen works but may flicker on resume.
- Frozen games don't survive a **restart**, only a power-off through QuickSwitch.
- Frozen games are paged back in as they're used, so with little free RAM a resumed game can
  stutter for a moment while it loads its memory back.
- If anything ever looks stuck: tray icon → **Resume all games**, or run `qs panic`.

</details>

## QS Launcher

Open **QS Launcher** from the Start menu (or boot into it on Linux). The taskbar is hidden while
it's in charge; **Power → Return to desktop** brings it back.

| Button | Home and Library | In a game |
|---|---|---|
| **A** | Play or resume | |
| **B** | Power: Return to desktop, Sleep, Power off and keep my games, Restart, Shut down | Back to the game (from the quick menu) |
| **X** | Close a game (press twice) | |
| **Y** | Settings (Home), search (Library) | |
| **Menu** | The game's options | |
| **View** | Sort the Library | |
| **LB / RB** | Switch between Home and Library | |
| **LT / RT** | Filter the Library: Installed, All, Not installed, Favourites, Hidden, genres | |
| **Guide** | | Pause the game and open the quick menu: Resume, Home, Close, switch game, Power off |

The keyboard and mouse work too: arrows, Enter, Esc, Delete, F1–F3, Page Up/Down (LB/RB) and
Home/End (LT/RT). In a game, holding **View + Menu** or pressing **Alt+F5** also opens the quick
menu. Starting another game pauses the one you were playing, like on a console.

- **Home** shows the selected game's art, a **Quick Resume** row (running and paused games with
  their last frame) and **Quick picks** (favourites, then recently played).
- **Library** has every game in a grid, including Steam games you've played before but haven't
  installed. Steam, Epic and GOG games are found automatically. **Settings → Add a game** adds
  any other game by picking its program or installer; `library.toml` (Settings → Add or hide
  games) can be edited by hand.
- **Installing a Steam game:** press A on it in the Library. Steam's install dialog opens with the
  controller working as a mouse; pick a drive and Install, and QS Launcher comes back. Progress
  shows on Home.
- **Quick settings** (Settings, and the Guide menu over a game): sound output, volume, brightness
  and the controller mouse (left stick moves, A clicks, B right-clicks, Y opens a keyboard, Guide
  turns it off). The controller's battery shows next to the clock.
- **Resuming** zooms from the game's card into its last frame and holds it until the game is
  running again, so the desktop never shows in between.
- **Settings → Start QS Launcher when I sign in** boots into it instead of the tray app.

> [!TIP]
> On Windows, turn off **Settings → Gaming → Game Bar → Open Game Bar using this button on a
> controller**, and **Steam → Settings → Controller → Guide Button Focuses Steam**. Otherwise the
> Guide button also opens Game Bar or the Steam overlay.

## QS Launcher on Linux

Same screens as on Windows, as a gamescope session of its own. It reads Steam (native, Flatpak or
Snap), Lutris and Heroic libraries. See [docs/LINUX.md](docs/LINUX.md) for the full design.

<details>
<summary><b>Windows games: Proton and Wine</b></summary>

Windows games run without opening their store: games added in the launcher, and Lutris and Heroic
games (read from the store's own settings). Each gets its own Wine prefix. Proton runs through
[umu](https://github.com/Open-Wine-Components/umu-launcher) when `umu-run` is installed
(recommended), else through Proton's own script.

- A game's options → **Compatibility** picks its Proton or Wine version and switches (DXVK,
  Esync/Fsync, FSR, MangoHud, gamemode). For Steam games it sets Steam's own Proton version for
  the game (Steam is closed and reopened for it).
- **Settings → Compatibility tools** downloads the newest GE-Proton or Wine-GE and sets the
  default. Proton and Wine builds from Steam, Lutris, Heroic and the system are found too.

</details>

<details>
<summary><b>Quick settings, sleep and memory</b></summary>

Quick settings work as on Windows, through what the distro already runs:

| Setting | Through |
|---|---|
| Sound output, volume, mute | PipeWire (`wpctl`, `pw-dump`) |
| Brightness | gamescope, so it works on TVs too |
| Controller battery | the kernel's power-supply entries |
| Sleep, Freeze on sleep | logind; games are paused before the PC sleeps and resumed on wake |
| Controller wake | a udev rule, part of the install |

Paused games are moved out of RAM to swap (see [Requirements](#linux)). For Steam games
(which Steam starts) and for loading a game's memory back before it resumes, QS Launcher needs the
`cap_sys_nice` capability, which every install gives it. **Power off** in the power menu
hibernates with every game paused, if hibernation is set up.

</details>

<details>
<summary><b>gamescope options, controllers and fonts</b></summary>

- **gamescope options** (resolution, refresh rate, HDR) go on one line in
  `~/.config/qs-launcher/gamescope.conf`, for example `-W 3840 -H 2160 -r 120`.
- **Controllers.** Xbox, PlayStation, Switch and most others work, wired or Bluetooth; the
  Xbox/PS/Home button is Guide. The controller mouse needs `/dev/uinput` to be writable, which
  Steam's udev rules (`steam-devices`) already allow. In the session, Y in controller-mouse mode
  shows the launcher's own keyboard; on a desktop it shows [Onboard](https://launchpad.net/onboard)
  if it's installed.
- **Fonts.** To look exactly like the Windows launcher it needs the Windows fonts, which can't be
  shipped with it. With Windows on another drive of the same PC they're found automatically.
  Otherwise copy `SegUIVar.ttf`, `segoeui.ttf`, `segoeuib.ttf`, `seguisb.ttf`, `segoeuil.ttf` and
  `SegoeIcons.ttf` from `C:\Windows\Fonts` on a Windows PC you own to
  `~/.local/share/qs-launcher/fonts/`. Without them it uses built-in fonts, and icons from a small
  font made from Microsoft's open [Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons)
  (MIT, see `bins/qs-launcher/assets/qs-icons.LICENSE.txt`).
- On a desktop (outside the session) it opens full screen; `QS_WINDOWED=1` gives a window.

</details>

## Development

```
crates/qs-core              domain types, process-tree logic, deny list (pure, no I/O)
crates/qs-platform          the platform interface
crates/qs-platform-windows  NtSuspendProcess, working-set trim, prefetch, windows, Job Objects,
                            audio mute, screenshots, memory status, sleep events, hibernate
crates/qs-platform-linux    systemd scopes, cgroup freezer, memory.reclaim, process_madvise,
                            gamescope, PipeWire, logind, controllers
crates/qs-store             freeze journal, settings, session list
crates/qs-ipc               named-pipe protocol between the app and qs-launch
crates/qs-testkit           fake games and end-to-end tests
crates/qs-engine            the engine both apps share: freeze/resume, memory manager, sleep and
                            power-off, screenshots, resume cover, notifications, autostart
crates/qs-library           game library: Steam, Epic, GOG, Lutris, Heroic, your games, cover art
bins/quickswitch            QuickSwitch.exe: tray, shortcuts, window (Windows)
bins/qs-launcher            QS Launcher: full-screen library, controller, Guide menu
bins/qs-launch              start-or-resume stub behind desktop shortcuts (Windows)
bins/qs                     command-line tool (Windows and Linux)
scripts/                    install.ps1, end-to-end tests, previews, Linux packaging
packaging/                  Arch PKGBUILD, Fedora spec
```

```powershell
cargo test --workspace                     # unit and process-level tests
powershell -File scripts\e2e-windows.ps1   # full app flow: simulated Alt+F5/F6, sleep and wake
powershell -File scripts\e2e-memory.ps1    # memory manager under real memory pressure
```

- **Command line:** `qs freeze <game> [--evict]`, `qs thaw <game>`, `qs status`, `qs panic`.
- **Previews:** `scripts/preview.sh <QSLauncher> out.png [home|library|options|compat|tools|files]`
  (Linux, needs `xvfb-run`) and `scripts\preview.ps1` (Windows) render a screen with the sample
  library. CI renders them on every push (artifact `launcher-preview-linux`).
- **README images:** the screenshots come from those renders; `docs/images/diagrams.py` draws the
  diagrams and `scripts/preview/make-covers.py` the sample games' covers.
- **CI** runs the tests on Windows and Linux, drives QS Launcher inside a headless gamescope with a
  virtual controller, tests PipeWire and sleep handling, and builds, installs and removes each
  Linux package.

## Docs

| | |
|---|---|
| [Spec sheet](docs/SPEC.md) | What QuickSwitch does, performance budget, safety rules, [roadmap](docs/SPEC.md#11-roadmap) |
| [Architecture](docs/ARCHITECTURE.md) | How it's built, including the v2 Linux *capsule* for reboot-proof saves |
| [Linux](docs/LINUX.md) | QS Launcher as a gamescope session, Proton/Wine per game, packaging |
