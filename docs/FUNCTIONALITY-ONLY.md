# QuickSwitch, functionality-only edition

The `functionality-only` branch is QuickSwitch without the launcher. Steam Big Picture stays the
interface: library, store, launching, Steam Input and the overlay. QuickSwitch runs in the
background and adds what Steam lacks: **suspend a game, play another, and come back to the first
exactly where you left it.**

| Part | What it is |
|---|---|
| `qs-service` | Background user service. Tracks games, freezes and thaws them, handles the controller shortcut, follows Steam's focus, manages memory and VRAM, and serves the socket API. |
| `qs-wrap` | Steam launch option (`qs-wrap %command%`). Starts the game inside its own cgroup scope. |
| `qs` | Command line: `qs sessions`, `suspend`, `resume`, `toggle`, `close`, `mem`, `recover`. |
| `qs-overlay` | Optional small full-screen list for a controller: resume, suspend, close, RAM and VRAM. Also the "video memory is short" prompt. |

Nothing runs as root. Nothing in Steam's files is edited.

The launcher edition is still on the main line of branches. Both share the reliability work
described in [RELIABILITY.md](RELIABILITY.md).

## Status: implemented, tested, experimental

| | Implemented | Tested here (real kernel, synthetic games) | Not yet verified |
|---|---|---|---|
| Wrapper scope, discovery, per-game state machine | yes | yes, end to end | with real Steam games |
| Suspend / resume over the socket and CLI | yes | yes: accepted in about 0.3 ms, kernel-verified in under 3 ms | with a multi-GB game |
| Rapid and simultaneous presses, nothing replayed | yes | yes, 16 runs | with a physical controller |
| Service restart keeps games suspended; stop thaws them | yes | yes | |
| `qs recover`, emergency thaw | yes | yes | |
| Controller shortcut (held chord, fires once) | yes | chord logic unit-tested | **with a real controller, and Steam Input on** |
| Resume when Steam brings a suspended game back | yes | no | **with Steam in gamescope (experimental)** |
| Return to Big Picture after suspending | yes (`steam -ifrunning steam://open/bigpicture`) | no | **experimental** |
| Adopting a Steam game started without the wrapper | yes, best effort | adoption code tested in `qs-testkit` | with Steam |
| Memory presets, cancellable reclaim | yes | yes (shared code) | under real memory pressure |
| VRAM per session; warning before launch | yes | NVML numbers checked against `nvidia-smi` | the prompt with two real games |
| Suspend pictures | yes | no | what gamescope shows for a frozen game |
| Sleep/wake integration | yes | no | a real sleep cycle |
| Overlay | yes | builds and starts; no errors | look and controller use (not screenshotted) |
| Decky Loader plugin | no (research only) | | |

## Install

```sh
git checkout functionality-only
cargo build --release -p qs-service -p qs-overlay -p qs
scripts/service/install.sh            # as yourself, not root
```

The installer copies `qs-service`, `qs-wrap`, `qs-overlay` and `qs` to `~/.local/bin`. It also
installs `~/.config/systemd/user/quickswitch.service`, enables it and starts it. The service
starts with your graphical session (`graphical-session.target`).

| Task | Command |
|---|---|
| Install without starting | `scripts/service/install.sh --no-start` |
| Uninstall (thaws everything first) | `scripts/service/install.sh --uninstall` |
| Status | `systemctl --user status quickswitch` |
| Log | `journalctl --user -u quickswitch -f` |
| Run by hand | `qs-service` (logs to the terminal) |

### Setting up a game in Steam

**Often nothing to do.** Recent Steam clients start each game in a systemd scope of its own,
`app-steam-app<appid>-<pid>.scope`, which holds the reaper, Proton, wineserver and the game.
The service tracks those scopes as sessions directly. Check with `qs sessions` while a game
runs: if the game is listed, it is ready.

On the test machine (Hyprland, CachyOS), Cyberpunk 2077 was found this way with all 18
processes, without any launch option.

**If a game isn't listed** (an older Steam, or a game started outside Steam), use the wrapper.
For each game you want to suspend, open Steam → the game → **Properties → General → Launch
Options**:

```
~/.local/bin/qs-wrap %command%
```

If the game already has options, put `qs-wrap` just before `%command%`, after any variables. For
example: `PROTON_LOG=1 ~/.local/bin/qs-wrap %command% -dx12`.

The wrapper creates the scope `qs-steam-<appid>-<pid>.scope` and then becomes the game. Every
process the game ever starts is born inside the scope, so the whole game freezes together. If the
scope can't be created, the game still starts, just without QuickSwitch.

**Without the wrapper:** with `adopt_unwrapped = true` (the default), using the shortcut on a
Steam game started without it moves the game's process tree (from Steam's
`reaper SteamLaunch AppId=…`) into a scope at that moment. This works, but it is second best:
memory the game used before the move stays charged to Steam's cgroup.

## Using it

### Controller shortcut

**Hold View + Menu (Back + Start) for half a second.**

- **A running game in front:** it is suspended, muted and pictured, and Steam comes to the front.
- **Steam in front:** the most recently suspended game resumes.
- **A suspended game in front:** it resumes.

The shortcut fires **once per hold**. To use it again, let go of a button. A press during a
transition is ignored (the log says so). It is never queued, so nothing happens late. The service
reads every controller (evdev, through gilrs), including Steam Input's virtual pad, and grabs
nothing, so games and Steam still see the buttons.

To change it, edit `~/.config/quickswitch/config.toml`:

```toml
controller_shortcut = "LB+RB+View"   # any buttons joined with +
controller_hold_ms = 500             # how long to hold
```

- **Button names:** `A B X Y LB RB LT RT View Menu Guide Up Down Left Right LS RS`.
  - `Back` and `Select` are aliases for `View`, and `Start` for `Menu`.
  - `L1`/`R1`/`L2`/`R2` are aliases for `LB`/`RB`/`LT`/`RT`, and `L3`/`R3` for `LS`/`RS`.
- **Triggers** count as pressed past half travel.
- **Avoid `Guide`.** Steam owns the Guide button in Big Picture and gamescope.
- **In-game conflicts.** A game might use View + Menu itself (holding both is rare). If it
  does, add a shoulder button, as in the example above.

Restart the service after a change: `systemctl --user restart quickswitch`.

### Steam brings a suspended game back

In Big Picture, a suspended game still shows as running, because its processes exist. When you
pick it, Steam puts its window in front. With `resume_on_focus = true` (the default), the
service sees the window come to the front and resumes the game. For 1.5 s after a suspend, focus
on that game is ignored, so the suspend can't undo itself.

### Command line

```
$ qs sessions
  1  suspended    Red Dead Redemption 2  (RAM 309.7 MiB, swap 0 B, VRAM 0 B, 1 processes)
  2  running      BioShock Remastered  (RAM 2.9 MiB, swap 0 B, VRAM 0 B, 1 processes)
$ qs suspend 2 --wait        # waits until the kernel confirms
accepted: suspending
suspended in 5.8 ms
$ qs resume 1
$ qs toggle                  # what the shortcut does
$ qs mem                     # RAM, swap, VRAM, per game
$ qs close 2                 # ends the game for good: unsaved progress is lost
$ qs recover                 # thaws everything (emergency)
```

The transcript is from the test machine, with stand-in processes as the "games".

### Overlay

`qs-overlay` opens a full-screen list of the games QuickSwitch holds, with RAM and VRAM and the
picture taken when each was suspended.

| Controller | Keyboard | Action |
|---|---|---|
| A | Enter | Resume or suspend |
| X, twice within 3 s | Delete, twice | Close |
| B | Escape | Leave |

To open it from Big Picture, add `~/.local/bin/qs-overlay` as a non-Steam game.

## Couch mode

Couch mode puts Steam's console interface (Big Picture as on a Steam Deck, including its
quick-access menu and performance overlay) in a full-screen gamescope window on your normal
desktop. Going to the desktop and back is just a window switch, so **Steam and the game you are
playing keep running**.

A separate gamescope login session (SteamOS, `gamescope-session-steam`) can't do that.
Leaving it ends gamescope, and with it Steam and every game drawing to it, because a running
program can't move to another display.

| | Command | Controller |
|---|---|---|
| Couch mode (starts it if needed) | `qs-couch`, or the "Couch mode" app | hold **View + LB + RB** |
| Back to the desktop | `qs-couch desktop` | hold **View + LB + RB** again, or in Steam: Power → the entry that leaves Big Picture |
| Close couch mode | `qs-couch stop` (refused while a game runs) | — |

**It changes nothing in your desktop's settings.** It asks the running window manager, at run
time and through that manager's own tool, to show and hide couch mode:

- **Hyprland:** a special workspace, `couch`, shown over the desktop and hidden again.
  - Both command syntaxes work: the Lua one (0.57 and later) and the classic one. A command that
    does nothing tells which one this Hyprland uses.
- **Sway:** a workspace, `couch`, and back to the workspace you came from.
- **Other desktops** (KDE, GNOME…): couch mode is an ordinary full-screen window. Switch with your
  desktop's own keys (Alt+Tab, workspaces). "Switch to Desktop" can't do it for you there.

**How it starts.** Steam has to start inside gamescope. A Steam already running on the desktop is
closed first, but only if no game is running in it: a game can't move into gamescope. Couch mode
runs as its own user service, `qs-couch.service`.

**Leaving Big Picture from Steam's menu.** The service watches couch mode's gamescope. When Steam
leaves Big Picture (gamescope's focus goes from the Big Picture window to Steam's main window,
`Steam`, both app 769), the service shows the desktop and reopens Big Picture behind it with
Steam's own `steam://open/bigpicture`. The next time you come back, couch mode looks as you left
it. Tested on the test machine with `steam://close/bigpicture`, which leaves Big Picture the same
way: the desktop showed within 0.5 s, and Big Picture was back in couch mode.

**Why not Steam's "Switch to Desktop".** Couch Steam doesn't run in SteamOS mode (`-steamos3`).
In that mode the button starts a logout: Steam runs `steamos-session-select` and then waits for
the session to end, showing "Switching to Desktop…" until Steam exits. Tried on the test machine
with a stand-in command that only switched to the desktop: the desktop showed, but Steam stayed
on that screen for good. Steam calls SteamOS's other helpers by fixed paths under `/usr/bin`
(seen in its log), so they can't be replaced without root either.

**Settings** go in `~/.config/quickswitch/couch.conf` (optional, shell syntax):

```sh
GAMESCOPE_ARGS='--adaptive-sync'   # extra gamescope options (HDR, filters, ...)
STEAM_ARGS='-gamepadui'            # the default. Not SteamOS's -steamos3 -steampal -steamdeck:
                                   # see "Why not Steam's Switch to Desktop"; -steamdeck also
                                   # switches Steam to its Steam Deck build and tells games they
                                   # run on a Deck
GAME_WIDTH=1280 GAME_HEIGHT=720    # resolution games see; default: the screen's
```

**Games that ask for Wayland.** Couch Steam doesn't see your desktop's Wayland display, so a game
launched with `PROTON_ENABLE_WAYLAND=1` falls back to X11 inside gamescope instead of opening
outside it.

**Tested so far:**
- gamescope in Steam mode as a window on Hyprland 0.57 with an RTX 3050: renders at the screen's
  144 Hz.
- Showing and hiding the couch workspace.
- The service following Steam into a gamescope display, suspending the game it shows, and resuming
  it when gamescope shows it again.

**Not tested yet:**
- Real Steam in couch mode.
- Sway.

## Settings

Settings live in `~/.config/quickswitch/config.toml`. Every key is optional; these are the
defaults:

```toml
memory_mode = "balanced"      # "disabled" | "balanced" | "aggressive" (RELIABILITY.md §2)
vram_guard = "warn"           # "off" | "warn" | "single_session"
vram_reserve_mib = 768        # free VRAM below which a launch is risky
controller_shortcut = "View+Menu"
controller_hold_ms = 500
couch_shortcut = "View+LB+RB"  # couch mode <-> desktop; "" turns it off
mute_frozen = true            # mute a suspended game's audio streams
freeze_on_sleep = true        # suspend running games before the PC sleeps, resume on wake
resume_on_focus = true        # resume a suspended game Steam brings to the front
return_to_steam = true        # show Big Picture after suspending
adopt_unwrapped = true        # take in Steam games started without qs-wrap
thaw_on_exit = true           # stopping the service thaws every game
previews = true               # save a picture of each game as it is suspended
```

**Which `memory_mode`?** `balanced` is the most reliable choice and the default: suspends and
resumes are instant, and a suspended game is moved to swap only when RAM is actually running
out. `disabled` leaves all of it to the kernel. `aggressive` swaps a game out the moment it is
suspended, which frees RAM sooner but makes the resume slower (seconds for a large game).

**Video memory on a 4 GB card.** A suspended game keeps its VRAM, and the driver doesn't move it
out (see the research notes below). Starting a second big game next to a suspended one can then
fail or stutter. With `vram_guard = "warn"`, `qs-wrap` asks the service before each launch. If
free VRAM is below `vram_reserve_mib` while a suspended game holds some, the overlay asks you to:

- close the suspended game and start the new one;
- start anyway;
- or not start.

`single_session` allows one game at a time and asks you to close the other.

## Socket API

The service listens on `$XDG_RUNTIME_DIR/quickswitch-service.sock` (mode 0600). Messages are
newline-delimited JSON, one request then one reply, and a connection can carry many. The types
are in `crates/qs-ipc/src/service.rs`, and `qs_ipc::service::client::Client` is a ready client.

| Request (`op`) | Reply (`reply`) |
|---|---|
| `{"op":"list"}` | `sessions` |
| `{"op":"status","id":1}` | `session` or `error` |
| `{"op":"suspend","id":1}` | `accepted` (with the state now, also when already suspended), `busy`, `error` |
| `{"op":"resume","id":1}` | the same |
| `{"op":"toggle"}` | the same (what the shortcut does) |
| `{"op":"terminate","id":1}` | `ok` |
| `{"op":"memory"}` | `memory` (RAM, swap, VRAM, and every session) |
| `{"op":"recover"}` | `recovered` (`thawed`, `failed`) |
| `{"op":"pre_launch","appid":480}` | `launch` (`warning`, `block`, `offer_close`) |

Requests are answered at once. `accepted` means the transition has started; poll `status` (or
use `qs … --wait`) to see it finish.

The following exchange was captured from the service:

```
> {"op": "suspend", "id": 1}
< {"reply":"accepted","id":1,"state":"suspending"}
> {"op": "suspend", "id": 1}
< {"reply":"accepted","id":1,"state":"suspended"}
> {"op": "status", "id": 1}
< {"reply":"session","session":{"id":1,"title":"sleep","appid":480,"state":"suspended","cgroup":"/sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/app.slice/qs-steam-480-68221.scope","suspended_at_ms":1796978372046,"resident":0,"swapped":0,"vram":null,"processes":1,"last_error":null}}
```

The states are `running`, `suspending`, `suspended`, `resuming`, `recovery_required` and
`exited`.

## How it fits together

```
Steam ──launch option──► qs-wrap ──creates──► qs-steam-<appid>-<pid>.scope ──exec──► game
                            │ pre_launch?                    ▲ cgroup.freeze / events
                            ▼                                │
  controller (evdev) ──► qs-service ◄── socket ── qs, qs-overlay
  focus (X11/gamescope) ──►   │ ── steam://open/bigpicture ──► Steam
                              └── state: ~/.local/state/quickswitch/service/
```

- **The kernel is the source of truth.** The service finds sessions by listing `qs-*.scope`
  cgroups and reading `cgroup.events`.
- **State on disk.** `service/sessions.json` keeps only names, ids and suspend times, so a
  restarted service finds the same games with the same ids. `service/journal` records freezes.
  An entry is removed only after its thaw is verified.
- **Stopping the service:**
  - **SIGTERM** (`systemctl --user stop` or `restart`) thaws every game first, when
    `thaw_on_exit` is on.
  - **SIGUSR1** (`systemctl --user kill -s USR1 quickswitch`) exits and keeps games suspended;
    systemd starts the service again.
  - **A crash** keeps them suspended too, and the next start finds them.

## Troubleshooting

| Problem | Check |
|---|---|
| `qs sessions` says the service isn't running | `systemctl --user status quickswitch`; `journalctl --user -u quickswitch -e`. |
| Anything unclear | Run `qs-service --probe`. It prints what the service sees, and changes nothing: the display, Steam's display, the window manager it can ask (and its syntax), whether that is gamescope, the window in front, and its game scope. |
| The game isn't listed | Its launch options must contain `qs-wrap %command%`. Steam's game log (or `journalctl --user`) should show `qs-wrap: running in …`. Run `systemctl --user list-units 'qs-*'`. |
| The shortcut does nothing | Is the log line `controller shortcut: hold …` there? `can't read controllers` means no readable `/dev/input/event*`. Joysticks normally get a per-user permission from logind when they connect (`getfacl /dev/input/by-id/*-event-joystick`). Other log lines to look for: `shortcut pressed`, then `shortcut → …`. |
| The shortcut reports "busy" | The press came during a transition and was dropped on purpose. Press again. |
| A suspended game doesn't resume when picked in Steam | `resume_on_focus` needs a display: look for `no DISPLAY` in the log. Use the shortcut or `qs resume <id>`. |
| Resuming is slow | Check `memory_mode`: `aggressive` swaps games out. The log line `… MiB left RAM` shows when that happened. |
| A game stays frozen | `qs recover`, or by hand: [RELIABILITY.md §5](RELIABILITY.md#5-emergency-recovery). |
| A second game crashes or stutters | VRAM. Run `qs mem`; close the suspended game, or set `vram_guard = "single_session"`. |

**Log lines to look for:**

- `Suspend X accepted (shortcut): N ms after the input, lock N us`
- `suspend X: Done, kernel N ms, N ms after the input`
- `resume X: Done, kernel N ms, window in front, N ms after the input`
- `…: dropped, it is suspending (shortcut)`

## Research findings

**Steam integration:**

- **The launch-option wrapper** (`%command%`) is Steam's documented way to run a game through
  another program. Steam passes `SteamAppId` and `SteamGameId` in the environment, and the
  wrapper uses `SteamAppId` to name the scope.
- **The reaper.** Steam starts every game under `reaper SteamLaunch AppId=<id> -- …`. That
  command line identifies a game's process tree without any undocumented interface, and adoption
  relies on it.
- **The window's app id.** gamescope lists the windows it can show, with their app ids and
  pids (`GAMESCOPE_FOCUSABLE_WINDOWS`), and the one it shows (`GAMESCOPE_FOCUSED_WINDOW`). Steam
  tags its games' windows with `STEAM_GAME`. The service uses these to read which window is in
  front.
- **Not verified:** what Steam does when you start a second game while a suspended one still
  counts as running. Neither the documentation found nor a test settled it; Big Picture on the
  desktop and in the gamescope session both need a test with real games. The VRAM prompt and `single_session` exist
  partly for this case.
- **Decky Loader** would put the session list in Steam's quick access menu. It is not done,
  because Decky itself needs root to install and injects code into Steam's UI. A plugin would only need to
  call this socket API. That is the right place for it, if it is wanted later.

**VRAM held by a frozen game:**

- **The dmem cgroup controller.** gamescope 3.16 and later use the `dmem` controller to protect
  the focused window's VRAM. On this machine `dmem` exists at the cgroup root but isn't delegated
  to the user manager, which only delegates `cpuset cpu io memory pids`. Using it would need
  either:
  - systemd delegating `dmem` to the user manager (not the case on this machine);
  - or root.
- **`VK_EXT_pageable_device_local_memory`** lets the driver page a process's VRAM to system RAM
  under pressure. Whether DXVK/VKD3D games on the NVIDIA driver release a *frozen* game's VRAM
  through it hasn't been tested. It is the most promising lead.
- **CRIU** can't checkpoint processes with graphics contexts. Its GPU support (and NVIDIA's
  `cuda-checkpoint`) covers compute only. Saving a game to disk and restoring it later isn't possible today.
- **Driver tricks.** Resetting or reloading the GPU to free memory would kill every client.
  QuickSwitch won't do it.

## Limitations

- **Linux only**, and it needs cgroup v2 with a systemd user session. Steam Deck/SteamOS, Bazzite
  and CachyOS all qualify.
- **Desktop focus.** The window in front is read from:
  - gamescope, inside gamescope (couch mode or a gamescope session);
  - otherwise Hyprland's socket or `swaymsg`, which also cover native Wayland games such as Proton
    with `PROTON_ENABLE_WAYLAND=1`;
  - otherwise X11.

  On other Wayland desktops a native Wayland game is invisible to the service. The shortcut then
  falls back to "the only running game, else the most recently suspended". In couch mode every
  game runs inside gamescope, so this doesn't apply there.
- **Native Wayland windows.** A frozen game can't answer the compositor's pings, so Hyprland may
  show its "not responding" dialog over a suspended game. Dismiss it with **Wait**, never with
  **Kill**. Suspend pictures aren't available for these windows.
- **Online and anti-cheat games** may disconnect while frozen. That is the game's server deciding,
  not QuickSwitch.
- **Unwrapped games.** A game started without `qs-wrap` and adopted later can't freeze memory
  charged to Steam's cgroup. Use the wrapper.
