# QuickSwitch

**Quick Resume for Steam games on Linux.** Suspend a game mid-frame, play another, and come back
to the first exactly where you left it, with no loading screen.

QuickSwitch has no interface of its own. Steam stays the interface (Big Picture, its library,
Steam Input, the overlay), and QuickSwitch runs next to it as a background user service:

- **In Steam's own session** (gamescope, as on SteamOS): press **Guide** and go to Home or the
  library, and the game is suspended. Press **Resume** in Steam, and it carries on.
- **On the desktop** (Hyprland, Sway, X11): hold **View + Menu** on the controller for half a
  second to suspend the game in front, and again to resume it.

A suspended game is frozen by the kernel (the cgroup v2 freezer): it uses no CPU, and its memory
can be moved out when the PC needs it. Nothing runs as root, nothing in Steam's files is edited,
and nothing in your desktop's settings is changed.

## Install

```sh
cargo build --release -p qs-service -p qs-overlay -p qs
scripts/service/install.sh
```

For console mode, install your distribution's Steam session and pick it on the login screen
(CachyOS: `gamescope-session-cachyos`; Arch: `gamescope-session-steam-git` from the AUR; Bazzite,
ChimeraOS and SteamOS have it built in).

Everything else (setting up games, the settings, the socket API, troubleshooting, and what is
tested and what isn't) is in **[docs/FUNCTIONALITY-ONLY.md](docs/FUNCTIONALITY-ONLY.md)**. How
suspending is kept reliable: [docs/RELIABILITY.md](docs/RELIABILITY.md).

**A game stays frozen?** `qs recover` thaws every game QuickSwitch froze.

## Branches

| Branch | What it is |
|---|---|
| `main` | This: the service next to Steam. |
| `deprecated/launcher` | The earlier edition, with its own console launcher (QS Launcher) and a Windows tray app. No longer developed. |
| `deprecated/linux-reliability` | The reliability work, now part of `main`. |
| `deprecated/linux-rdr2-fixes` | Experimental fixes for Red Dead Redemption 2 on the launcher edition. |
