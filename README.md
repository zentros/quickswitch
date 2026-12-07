# QuickSwitch

Xbox-style **Quick Resume for PC games** on Windows and Linux, written in Rust.

Press **Alt+F5** in a game and it freezes in place: no CPU, no GPU work, no sound, its memory
moves to disk, and it disappears from the taskbar. Press **Alt+F6** (or use the QuickSwitch window
or the game's desktop shortcut) and it continues from the same frame, with no loading screen.

> **Status: M1.5 on Windows, plus QS Launcher L1.** Tray app with freeze and resume shortcuts, a window listing frozen
> games with their last frame, memory management, freeze-on-sleep, power-off resume, notifications
> and a crash-safe journal. On
> Linux, the `qs` command-line tool works (freeze / evict / thaw), and QS Launcher runs as a
> gamescope session with its quick settings, running Windows games with Proton or Wine picked
> per game, installed from a package (Arch, Fedora) or a tarball (see [docs/LINUX.md](docs/LINUX.md)). See the
> [roadmap](docs/SPEC.md#11-roadmap).

## Install (Windows)

Needs [Rust](https://rustup.rs). From the repository folder:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

This builds QuickSwitch and QS Launcher, installs them to `%LOCALAPPDATA%\Programs\QuickSwitch`
(no admin needed), adds Start menu entries for both and starts QuickSwitch in the tray. It starts with Windows; you can turn that off in
Settings.

## Use it

| To… | Do this |
|---|---|
| Freeze the game you're playing | Press **Alt+F5** |
| Resume the game you froze last | Press **Alt+F6** |
| See frozen games, resume, pin or quit one | Click the tray icon (or press Alt+F5 on the desktop). The badge on the icon counts frozen games. |
| Resume a specific game | Click **Resume**, or double-click its QuickSwitch desktop shortcut |
| Turn off the PC without losing your games | **Power off and keep my games** (window or tray menu) |
| Change shortcuts or behaviour | Open the window → **Settings** |

### What happens automatically

- **Last frame.** Each frozen game's card shows the picture it was frozen on. When you resume, that
  picture covers the window until the game is back, so there's no black flash.
- **Sound.** Frozen games are muted, so a paused game can't buzz or loop; the sound comes back on
  resume.
- **Sleep.** When the PC goes to sleep, the game you're playing is frozen, and it's resumed when the
  PC wakes up.
- **Memory.** When RAM gets tight, frozen games still in RAM are moved to disk. When RAM and the
  pagefile are nearly full, QuickSwitch offers to close the oldest frozen game. It always asks and
  never picks a **pinned** game. Starting a game from a QuickSwitch shortcut asks first too.
- **Notifications** confirm freezes and resumes. Windows hides them while you play fullscreen.

### Power off and keep your games

This freezes every game and **hibernates** the PC (Windows saves all of memory to disk). Turn it on again and your
games are frozen where you left them; resume them from QuickSwitch. It needs hibernate to be
turned on: if it's off, **Settings → Turn on hibernate** does it (Windows asks for admin permission).
A Windows Update restart still loses frozen games.

### Resume from a desktop shortcut

Freeze the game once, then click **Desktop shortcut** in QuickSwitch. Double-clicking that
shortcut starts the game, or resumes it if it's frozen.

### Good to know

- **Steam and other launchers keep showing a frozen game as Running.** The game is still running
  as far as Windows is concerned (it's paused, not closed), and launchers watch the game's own
  process. **Don't press Steam's STOP** on a frozen game, because that ends it. Resume it from
  QuickSwitch instead.
- **Don't freeze online games or games with anti-cheat** (Valorant, Fortnite, Apex, CoD, anything
  with EasyAntiCheat / BattlEye). Online games will disconnect, and anti-cheat might treat it as
  tampering. Anti-cheat detection arrives in M2.
- Use **borderless or windowed** mode. Exclusive fullscreen works but may flicker on resume.
- Frozen games don't survive a **restart**, only a power-off through QuickSwitch (above).
- If anything ever looks stuck: tray icon → **Resume all games**, or run `qs panic`.

## QS Launcher (console mode)

**QS Launcher** is the same engine in a full-screen, controller-first app, like a console home
screen. Open it from the Start menu. Use whichever you like: starting one app hands over from the
other, and frozen games stay frozen.

- **Console mode.** The taskbar is hidden while QS Launcher is in charge. **Power** (top right,
  or B on Home) has **Return to desktop**, which brings the taskbar back; showing Home again
  hides it. Power also has Sleep, Power off and keep my games, Restart and Shut down.
- **Home** shows the selected game's key art and logo, a Quick Resume row (running and paused
  games with their last frame) and Quick picks (your favourites, then your most recently played
  games). **LB/RB** switch between the **Home** and **Library** pages, shown at the top. The
  Library has every game in a grid, including Steam games you've played before but haven't
  installed. LT/RT filter it (Installed, All, Not installed, Favourites, Hidden, genres), View
  sorts it and Y searches with an on-screen keyboard. Steam, Epic and GOG games are found
  automatically; **Settings > Add a game** adds any other game by picking its program (or its
  installer) with the controller, and `library.toml` (Settings > Add or hide games) can be edited
  by hand.
- **Menu** on a game (or right-click) opens its options: play, favourite, launch arguments,
  verify files (Steam), hide, and uninstall; on Linux also its Proton or Wine version.
- **Installing** a Steam game: press A on it in the Library. Steam's install dialog opens with
  the controller working as a mouse; pick a drive and Install, and QS Launcher comes back. The
  download's progress shows on Home, and a message says when the game is ready.
- **Quick settings** (Settings, and the Guide panel over a game): sound output, volume,
  brightness and the controller mouse (left stick moves, A clicks, B right-clicks, Y opens a
  keyboard, Guide turns it off). The controller's battery shows next to the clock.
- **Resuming** zooms from the game's card into its last frame and holds it until the game is
  running again, so the desktop never shows in between.
- **A** plays or resumes, **X** closes a game (press twice), **Y** opens Settings, **B** opens
  Power. Keyboard: arrows, Enter, Esc, Delete, F1, F2, F3 (View), Page Up/Down (LB/RB), Home/End
  (LT/RT). The mouse works too.
- **Guide button** in a game (or hold **View + Menu**, or press **Alt+F5**) pauses the game and
  opens the quick menu beside its last frame: Resume, Home, Close, switch to another game,
  Power off. Guide or B returns to the game. Starting another game pauses the one you were
  playing, like on a console.
- **Settings > Start QS Launcher when I sign in** boots into it instead of the tray app.
- Turn off **Settings > Gaming > Game Bar > Open Game Bar using this button on a controller** in
  Windows, or the Guide button opens Game Bar too.
- Turn off **Steam > Settings > Controller > Guide Button Focuses Steam**, or the Guide button
  also opens the Steam overlay over Steam games (Shift+Tab closes it).

## QS Launcher on Linux (in progress)

The launcher builds and runs on Linux, with the same screens as on Windows; see
[docs/LINUX.md](docs/LINUX.md) for what works so far. It reads Steam (native, Flatpak or Snap),
Lutris and Heroic libraries, and opens full screen (`QS_WINDOWED=1` for a window).

**Fonts.** To look exactly like the Windows launcher it needs the Windows fonts, which can't be
shipped with it. With Windows on another drive of the same PC (dual boot) they're found
automatically. Otherwise copy these from `C:\Windows\Fonts` on a Windows PC you own to
`~/.local/share/qs-launcher/fonts/`: `SegUIVar.ttf`, `segoeui.ttf`, `segoeuib.ttf`, `seguisb.ttf`,
`segoeuil.ttf` and `SegoeIcons.ttf`. Without them the launcher uses built-in fonts for text, and
its icons come from a small built-in font made from Microsoft's open
[Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons) (MIT licence, see
`bins/qs-launcher/assets/qs-icons.LICENSE.txt`), sized and placed like the Segoe ones.

**Controllers.** Xbox, PlayStation, Switch and most other controllers work, wired or Bluetooth;
the Xbox/PS/Home button is Guide. The controller mouse needs `/dev/uinput` to be writable, which
Steam's udev rules (package `steam-devices`) already allow. On a desktop, Y in controller-mouse
mode shows [Onboard](https://launchpad.net/onboard) if it's installed; in the gamescope session it
shows the launcher's own keyboard, and Done types the text into the window underneath.

**Install (Linux).** Pick one; each installs `QSLauncher`, its gamescope session, and the rule
that lets a controller wake the PC:

- **Arch, CachyOS, EndeavourOS:** `scripts/linux/package.sh arch -si` from a checkout (builds and
  installs the package; needs `base-devel` and `rust`).
- **Fedora, Nobara:** `scripts/linux/package.sh rpm`, then
  `sudo dnf install dist/rpm/RPMS/x86_64/qs-launcher-*.rpm`.
- **Any distro, Bazzite included:** the tarball, `qs-launcher-<version>-x86_64.tar.gz` (built by
  `scripts/linux/package.sh tarball`, or downloaded from CI's `qs-launcher-linux-tarball` artifact).
  Unpack it and run `sudo ./install.sh` in its folder. It installs to `/usr/local`;
  `sudo ./install.sh --uninstall` removes it.

CI builds all three on every push (artifacts `qs-launcher-linux-tarball`, `qs-launcher-arch`,
`qs-launcher-fedora`). QS Launcher needs `gamescope` and PipeWire (`wireplumber`); install
`umu-launcher` too for Windows games.

**Console session (gamescope).** To boot straight into the launcher, like a console, run:

```sh
sudo qs-launcher-setup         # sudo qs-launcher-setup --off to undo
```

It signs you in automatically to the **QS Launcher** session through the display manager you have
(SDDM, GDM, LightDM or greetd). With none, it signs you in on the first console and starts the
session from there. Without it, pick **QS Launcher** on the login screen.

**Quick settings** work as on Windows, through what the distro already runs: sound outputs and
volume through PipeWire (`wpctl`, `pw-dump`), brightness through gamescope (so it works on TVs
too), the controller's battery from the kernel, and sleep through logind (with "Freeze on sleep",
games are paused before the PC sleeps and resumed when it wakes). A udev rule, part of the install,
lets a controller button wake the PC from sleep.

Paused games are moved out of RAM to swap, so keep swap at least the size of RAM. Games the launcher
starts can always be moved; for Steam games (started by Steam) and for loading a game's memory back
before it resumes, QS Launcher needs the `cap_sys_nice` capability, which the install gives it.
"Power off" in the power menu hibernates with every game paused, if hibernation is set up.

The session runs gamescope with the launcher as its main app; games show full screen one at a
time, and Guide brings up the panel over any of them. Extra gamescope options (resolution, refresh rate, HDR) go on one
line in `~/.config/qs-launcher/gamescope.conf`, for example `-W 3840 -H 2160 -r 120`. "Return to
desktop" in the power menu ends the session and shows the login screen, where you can pick your
desktop.

**Windows games (Proton and Wine).** Windows games run without opening their store: games added
in the launcher, and Lutris and Heroic games (read from the store's own settings). Each gets its
own Wine prefix. Proton runs through [umu](https://github.com/Open-Wine-Components/umu-launcher)
when `umu-run` is installed (recommended), else through Proton's own script. A game's options >
**Compatibility** picks its Proton or Wine version and switches (DXVK, Esync/Fsync, FSR, MangoHud,
gamemode); for Steam games it sets Steam's own Proton version for the game (Steam is closed and
reopened for it). **Settings > Compatibility tools** downloads the newest GE-Proton or Wine-GE and
sets the default. Proton and Wine builds from Steam, Lutris, Heroic and the system are found too.

**Preview.** `scripts/preview.sh <QSLauncher> out.png [home|library|options|compat|tools|files]` (Linux, needs `xvfb-run`) and
`scripts\preview.ps1` (Windows) render a screen with a sample library and built-in fonts. CI renders
the Linux ones on every push (artifact `launcher-preview-linux`) to check both systems draw the
same thing.

## Docs

- [Spec sheet](docs/SPEC.md): what QuickSwitch does, performance budget, safety rules, roadmap
- [Architecture](docs/ARCHITECTURE.md): how it's built, including the v2 Linux *capsule* for
  full-state, reboot-proof saves
- [Linux plan](docs/LINUX.md): QS Launcher in a gamescope session, native Proton/Wine per game

## How it saves state

| Tier | What happens | Survives reboot | Status |
|---|---|---|---|
| **T1 Freeze** | Every thread of the game's process tree is suspended; RAM/VRAM stay resident | No | ✓ |
| **T2 Freeze + Evict** | T1, then RAM is pushed to the pagefile/swap and prefetched back on resume (default) | No | ✓ |
| **PO Power-off** | Freeze everything, then hibernate the PC | Survives power-off | ✓ Windows |
| **T3 Capsule** | Game runs with forwarded GPU calls; process + GPU state saved to a file | Yes | v2, Linux |

Measured on Windows 11: freezing a test game takes 12–14 ms, moving 313 MiB to disk about 80 ms,
and resuming about 20 ms.

## Workspace

```
crates/qs-core              domain types, process-tree logic, deny list (pure, no I/O)
crates/qs-platform          ProcessBackend trait
crates/qs-platform-windows  NtSuspendProcess, working-set trim, prefetch, windows, Job Objects,
                            audio mute, screenshots, memory status, sleep events, hibernate
crates/qs-platform-linux    systemd scopes, cgroup.freeze, memory.reclaim, process_madvise
crates/qs-store             freeze journal, settings, session list
crates/qs-ipc               named-pipe protocol between the app and qs-launch
crates/qs-testkit           fake-game / fake-window-game and end-to-end tests
crates/qs-engine            the engine both apps share: freeze/resume core, memory manager, sleep and
                            power-off, screenshots, resume cover, notifications, pipe server, autostart
crates/qs-library           game library: Steam, Epic, GOG, manual entries, cover art
bins/quickswitch            QuickSwitch.exe: tray, shortcuts, window (Windows)
bins/qs-launcher            QS Launcher.exe: full-screen library, controller, Guide panel (Windows)
bins/qs-launch              start-or-resume stub behind QuickSwitch desktop shortcuts (Windows)
bins/qs                     command-line tool (Windows and Linux)
scripts/                    install.ps1, e2e-windows.ps1, e2e-memory.ps1
```

```powershell
cargo test --workspace                                 # unit + process-level tests
powershell -File scripts\e2e-windows.ps1               # full app flow: simulated Alt+F5/F6, sleep and wake
powershell -File scripts\e2e-memory.ps1                # memory manager under real memory pressure
```

The command-line tool is still there for scripting and Linux:
`qs freeze <game> [--evict]`, `qs thaw <game>`, `qs status`, `qs panic`.
