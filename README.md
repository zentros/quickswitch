# QuickSwitch

**Quick Resume for Steam games on Linux.** Suspend a game mid-frame, play something else, and come
back to it exactly where you left it, with no loading screen and no lost progress.

QuickSwitch has no interface of its own and doesn't replace anything. Steam stays in charge: Big
Picture, the library, Steam Input and the overlay all work as usual. QuickSwitch runs next to it
as a small background service and adds the one thing Steam lacks, the Xbox-style Quick Resume.

## How it feels

**In Steam's own session** (gamescope, the console mode SteamOS uses):

1. Playing a game, press **Guide** and go to Home or the library. The game is suspended.
2. Browse, change settings, start something else.
3. Pick the game and press **Resume**. It carries on from the exact frame it stopped on.

**On the desktop** (Hyprland, Sway or any X11 desktop), hold **View + Menu** (Back + Start) on
the controller for half a second to suspend the game in front, and again to resume it.

## What "suspended" means

The game isn't paused by the game itself; it is frozen by the kernel, with the cgroup v2 freezer:

- **No CPU and no GPU work.** The game stops between two instructions and stays there.
- **Its memory can be moved out.** When RAM runs short, a suspended game is the first to go to
  swap, and it comes back when the game resumes.
- **Every process of the game at once:** the game, Proton, Wine's server and launchers, all in
  one step, verified by the kernel before QuickSwitch says it's done.
- **Reliable:** a suspend or resume takes a few milliseconds; presses are never queued or
  replayed late; a crash or restart of the service never leaves a game in a half state, and
  `qs recover` thaws everything in an emergency.

Video memory stays with the game (the driver doesn't move it out). On a small graphics card,
QuickSwitch warns before a second big game starts next to a suspended one.

## Requirements

- Linux with cgroup v2 and a systemd user session (Arch, CachyOS, Fedora, Bazzite, SteamOS…).
- Steam. For console mode, your distribution's Steam session:

| Distribution | Steam session |
|---|---|
| CachyOS | `gamescope-session-cachyos` |
| Arch | `gamescope-session-steam-git` (AUR) |
| Bazzite, ChimeraOS, SteamOS | built in |

- Rust 1.85 or newer to build it.

Nothing runs as root, nothing in Steam's files is edited, and nothing in your desktop's settings
is changed.

## Install

```sh
git clone https://github.com/zentros/quickswitch
cd quickswitch
cargo build --release -p qs-service -p qs-overlay -p qs
scripts/service/install.sh
```

The installer puts the programs in `~/.local/bin` and starts the `quickswitch` user service.
`scripts/service/install.sh --uninstall` removes it again (thawing any suspended game first).

**Games.** Steam already runs each game in a cgroup of its own, which QuickSwitch uses, so most
games need no setup. Start one and check with `qs sessions`. If a game isn't listed, add
`~/.local/bin/qs-wrap %command%` to its Launch Options.

**Console mode.** Install the Steam session above, log out, and pick it on the login screen.
Steam's **Switch to Desktop** takes you back to the login screen, as on SteamOS. Switching
sessions closes Steam and its games, so save first.

## Using it

| | |
|---|---|
| `qs sessions` | the games QuickSwitch sees, with their state, RAM and VRAM |
| `qs suspend <id>` / `qs resume <id>` | suspend or resume a game |
| `qs toggle` | what the controller shortcut does |
| `qs close <id>` | end a game, suspended or not |
| `qs mem` | memory and video memory |
| `qs recover` | thaw every game QuickSwitch froze |
| `qs-service --probe` | what the service sees: display, window manager, the window in front |
| `journalctl --user -u quickswitch -f` | the service's log |

Settings are in `~/.config/quickswitch/config.toml`, every key optional:

```toml
freeze_with_steam = true          # Steam's session: Guide suspends, Resume resumes
controller_shortcut = "View+Menu" # the desktop shortcut; any buttons joined with +
controller_hold_ms = 500
memory_mode = "balanced"          # "disabled" | "balanced" | "aggressive"
vram_guard = "warn"               # "off" | "warn" | "single_session"
freeze_on_sleep = true            # suspend games before the PC sleeps
```

Restart the service after a change: `systemctl --user restart quickswitch`.

## Documentation

- **[docs/FUNCTIONALITY-ONLY.md](docs/FUNCTIONALITY-ONLY.md):** the full guide: every setting,
  the socket API, troubleshooting, research notes, limitations, and what is tested and what
  isn't.
- **[docs/RELIABILITY.md](docs/RELIABILITY.md):** how suspending is kept reliable, with
  measurements.

## Known limitations

- **Online and anti-cheat games** may disconnect while suspended. That is the game's server
  deciding.
- **Native Wayland games on a desktop** can't answer the compositor while frozen: Hyprland may
  show "not responding". Choose **Wait**, never **Kill**.
- **Leaving Steam's session** ends every game in it, suspended ones too, as on SteamOS.

## Branches

| Branch | What it is |
|---|---|
| `main` | This: QuickSwitch as a service next to Steam. |
| `deprecated/launcher` | The earlier edition, with its own console launcher (QS Launcher) and a Windows tray app. No longer developed. |
| `deprecated/linux-reliability` | The reliability work, now part of `main`. |
| `deprecated/linux-rdr2-fixes` | Experimental fixes for Red Dead Redemption 2 on the launcher edition. |
