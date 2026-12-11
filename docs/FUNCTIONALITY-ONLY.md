# QuickSwitch

QuickSwitch (this, the `main` branch) works next to Steam, without a launcher of its own. Steam Big Picture stays the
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

The earlier launcher edition is kept, no longer developed, on the `deprecated/launcher` branch.
Both share the reliability work described in [RELIABILITY.md](RELIABILITY.md).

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

## Steam session (console mode)

For a console-like setup, log into Steam's own gamescope session, the way SteamOS does it:
Steam's console interface, full screen, with gamescope driving the display and nothing else
running under it. QuickSwitch needs nothing extra there: the service is a user service, so it
starts in that session too and follows Steam to it.

**Install the session** (your distribution's package; it needs root once):

| Distribution | Package |
|---|---|
| CachyOS | `gamescope-session-cachyos` (CachyOS's "Deckify"; brings `jupiter-hw-support`) |
| Arch (AUR) | `gamescope-session-steam-git` (ChimeraOS's session) |
| Bazzite, ChimeraOS, SteamOS | built in |

Then pick **Steam Big Picture** (the name varies) on the login screen.

**Inside the session**, Steam's Power menu works as on SteamOS: Sleep, Restart and Shut Down
through logind, and **Switch to Desktop**, which ends the session and takes you back to the login
screen, where you pick your desktop. As on SteamOS, ending the session closes Steam and every game
in it, suspended ones too: a game can't outlive the gamescope that shows it. Leave a game in a
known state (a save) before switching.

**Suspending there** follows Steam (`freeze_with_steam`, on by default):

- **Guide, then Home or the library:** Steam's interface comes in front of the game, and the game
  is suspended a quarter of a second later. Steam's own list of what it wants shown
  (`GAMESCOPECTRL_BASELAYER_APPID`) says so; the service only reads it.
- **Resume** (Steam's button on the game): Steam puts the game first again, and it is resumed.
- The View + Menu shortcut isn't used there.

Tested with Cyberpunk 2077 in a nested gamescope with Steam's console interface: Guide → library
suspended the game within 5 ms of Steam's change (the kernel's freezer said `frozen 1`); Resume
brought it back where it stopped.

**Why not Steam in a window on the desktop.** An earlier version ran Steam's console interface in
a full-screen gamescope window on the desktop ("couch mode") so a game could keep running while
you went back to the desktop. It worked, but it fought Steam in ways a separate session doesn't:

- Steam's Switch to Desktop expects a logout. Steam waits for it behind a "Switching to
  Desktop…" dialog that can't be cancelled; clearing it meant closing and reopening Big Picture.
- On a 4 GB graphics card with Cyberpunk running, Steam couldn't set up graphics for those new
  windows. Its GPU process crashed three times, and Steam turned GPU rendering off for the rest
  of its run (`--disable-gpu`): a slow interface, and its menu over a black screen instead of
  the game.
- The desktop and Steam shared the graphics memory.

## Settings

Settings live in `~/.config/quickswitch/config.toml`. Every key is optional; these are the
defaults:

```toml
memory_mode = "balanced"      # "disabled" | "balanced" | "aggressive" (RELIABILITY.md §2)
vram_guard = "warn"           # "off" | "warn" | "single_session"
vram_reserve_mib = 768        # free VRAM below which a launch is risky
controller_shortcut = "View+Menu"
controller_hold_ms = 500
mute_frozen = true            # Windows: mute a suspended game (Linux never mutes: too slow)
freeze_on_sleep = true        # suspend running games before the PC sleeps, resume on wake
resume_on_focus = true        # resume a suspended game Steam brings to the front
return_to_steam = true        # show Big Picture after suspending
freeze_with_steam = true      # Steam's own session (gamescope): Guide/Home in front of a game suspends
                              # it, Resume resumes it; the controller shortcut is not used there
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
  - gamescope, inside gamescope (Steam's session);
  - otherwise Hyprland's socket or `swaymsg`, which also cover native Wayland games such as Proton
    with `PROTON_ENABLE_WAYLAND=1`;
  - otherwise X11.

  On other Wayland desktops a native Wayland game is invisible to the service. The shortcut then
  falls back to "the only running game, else the most recently suspended". In Steam's session
  every game runs inside gamescope, so this doesn't apply there.
- **Native Wayland windows.** A frozen game can't answer the compositor's pings, so Hyprland may
  show its "not responding" dialog over a suspended game. Dismiss it with **Wait**, never with
  **Kill**. Suspend pictures aren't available for these windows.
- **Online and anti-cheat games** may disconnect while frozen. That is the game's server deciding,
  not QuickSwitch.
- **Unwrapped games.** A game started without `qs-wrap` and adopted later can't freeze memory
  charged to Steam's cgroup. Use the wrapper.
