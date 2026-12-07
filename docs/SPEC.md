# QuickSwitch — Product Spec Sheet

> Xbox-style Quick Resume for Windows and Linux PCs. Written in Rust.
> Status: Draft v0.2 · 2026-12-06 · Companion doc: [ARCHITECTURE.md](ARCHITECTURE.md)

---

## 1. One-liner

Press a hotkey, pick another game, and the one you were playing **freezes in place**: no CPU, no GPU time, and its RAM gradually moves to disk. Switch back seconds or hours later and it continues from the same frame, with no load screen or main menu.

## 2. How state is saved (read first)

The Xbox can do this because no game touches real hardware: each title runs in a VM partition with a **paravirtualized GPU**, so the host can serialize everything, GPU state included. A normal PC process holds driver state, GPU memory and live connections to the display and audio servers, and nothing can serialize those from outside.

QuickSwitch has two answers. For games running normally it freezes them (T1/T2). For full saves it runs a game inside a **capsule** that recreates the Xbox model in user space (T3). The UI always shows which tier a game is in.

| Tier | Name | What happens | Survives reboot? | Platforms | Release |
|---|---|---|---|---|---|
| **T1** | **Freeze** | All threads of the game's process tree are suspended. RAM and VRAM stay resident. | ❌ | Windows + Linux | v1 |
| **T2** | **Freeze + Evict** | T1, then the game's RAM is pushed out to the pagefile or swap and prefetched back on resume. VRAM stays allocated. | ❌ | Windows + Linux | v1 |
| **PO** | **Power-off resume** | Every session is frozen, then the **whole PC hibernates** (OS S4). On power-on, every game is exactly where it was. | ✅ power-off<br>❌ reboot for updates | Windows + Linux | v1 |
| **T3** | **Capsule save** | The game runs isolated from the GPU and system services. All GPU calls are forwarded to a QuickSwitch renderer. Saving checkpoints the capsule's processes (CRIU) and the renderer's GPU state to a per-game save file. | ✅ reboot, updates, power-off; many saves | **Linux** (native + Proton) | v2, opt-in per game |

- **v1 = T1 + T2 + PO.** Instant switching between several open games, and games survive turning the PC off.
- **v2 = T3 capsule on Linux.** This is true Xbox Quick Resume: per-game saves that survive reboots. The cost is about 5–20% FPS for forwarded graphics calls, so it is opt-in per game.
- **Windows T3** stays a research item. Windows has no per-process checkpoint mechanism, so saving a process's kernel and window-system state would need an undocumented kernel driver (see ARCHITECTURE §14.9).

## 3. Goals / Non-goals

### Goals
- G1. Suspend and resume any **user-level** game process tree on Windows 10 22H2+/11 and Linux (kernel ≥ 5.19, cgroup v2).
- G2. Several concurrent suspended sessions ("slots"), default 4, bounded by RAM, VRAM and commit budgets.
- G3. Fast switcher overlay with thumbnails, opened by keyboard or gamepad.
- G4. Very small footprint, so it never costs the running game a frame.
- G5. Safe by default: never inject into games, never touch anti-cheat-protected titles, never leave a game frozen when QuickSwitch itself crashes.
- G6. No admin/root needed for the common case.
- G7. **Power-off resume** (v1): one action freezes all sessions and hibernates the PC. On wake, sessions are restored to the switcher.
- G8. **Capsule saves** (v2, Linux): per-game, reboot-proof saves of the complete game state, GPU included, with several save slots per game.

### Non-goals
- Per-game reboot-proof saves on **Windows** (research only, see §2).
- Restoring a capsule save on a **different GPU model or driver version** (v2 refuses with an explanation; see §9).
- Keeping online and multiplayer sessions alive. Servers will time you out, and we say so in the UI.
- Code injection, DLL hooks, or rendering-API interception of any kind.
- macOS.
- Steam Deck / gamescope session (planned for v1.x, see §11).

## 4. Target platforms

| | Windows | Linux |
|---|---|---|
| OS | Windows 10 22H2, Windows 11 23H2+ | Kernel ≥ 5.19 (needs `memory.reclaim`), systemd ≥ 247, cgroup v2 unified |
| Arch | x86_64, aarch64 (best-effort) | x86_64, aarch64 (best-effort) |
| GPU | Any WDDM 2.x driver | Mesa (amdgpu, i915/xe), NVIDIA proprietary ≥ 550 |
| Display | Desktop (DWM) | X11, Wayland (KDE/wlroots full; GNOME reduced overlay) |
| Game runtimes | Win32, DX9–12, Vulkan, OpenGL | Native, Proton/Wine, Flatpak Steam |
| Store integration | Steam, Epic, GOG, Xbox app (non-UWP-sandboxed titles), manual | Steam, Heroic, Lutris, manual |

## 5. Functional requirements

### 5.1 Sessions
| ID | Requirement |
|---|---|
| F-01 | Detect a game when it starts: store library match, user allowlist, or the "fullscreen + GPU-active > 30 s" heuristic. Ask once before adopting a heuristic match. |
| F-02 | Track the game's **whole process tree** (launcher children, crash handlers, Proton subprocesses), excluding shared infra (Steam client, `wineserver` when shared, `explorer.exe`). |
| F-03 | **Suspend** a session: snapshot thumbnail → mute audio → freeze tree → (optional) evict memory. |
| F-04 | **Resume** a session: prefetch memory → thaw tree → unmute → restore foreground focus. |
| F-05 | **Switch** = suspend the current foreground session and resume the target as one action. |
| F-06 | **Memory manager** (setting, default on). Every 3 s: if RAM use is ≥ 85%, the oldest frozen game still in RAM is moved to disk (T1 → T2). If RAM + pagefile is nearly used up (less than max(2 GiB, 5%) left), the window shows a banner and a notification offers to close the oldest unpinned frozen game; "Not now" snoozes it for 10 minutes. Starting a game through a QuickSwitch shortcut with less than max(4 GiB, 10%) left asks first. **Never closes a game without asking.** A slot limit (default 4) is planned. |
| F-07 | Pin sessions: a pinned game is never offered for closing. |
| F-08 | "Close session" = graceful `WM_CLOSE` / `SIGTERM`, then hard kill after timeout, only with user confirmation. |
| F-09 | Sessions whose process exits on its own are removed automatically (pidfd / process handle wait). |
| F-10 | **Panic resume:** a global hotkey and CLI command that thaws every frozen process QuickSwitch has ever frozen, even after a crash (journal-backed). |
| F-11 | **Freeze hotkey** (default `Alt+F5`, rebindable): freezes the game in the foreground. Memory is moved to disk by default (setting: "Move frozen games' memory to disk"). |
| F-12 | Frozen games **disappear from the taskbar and screen**: their windows are hidden *before* the freeze (the game's own thread must process the hide) and shown again on resume. |
| F-13 | **Relaunch = resume.** Double-clicking a QuickSwitch desktop shortcut (which runs `qs-launch`) resumes and focuses a frozen game instead of starting a second copy. |
| F-15 | **Resume shortcut** (default `Alt+F6`, rebindable): resumes the most recently frozen game. Also in the tray menu. |
| F-16 | **Last frame.** The freeze shortcut captures the game's picture before hiding it. A 320-px thumbnail shows on the game's card. On resume, the full frame covers the window (click-through, never focused) until the game is back, then fades out over about 0.4 s, so there is no black flash. |
| F-17 | **Mute while frozen** (setting, default on): the game's audio sessions are muted before the freeze and unmuted on resume. `qs panic` and an app restart unmute too. |
| F-18 | **Notifications** (setting, default on): "Froze X · 4.1 GB moved to disk", "Resumed X", memory warnings, "Welcome back" after power-off. Windows hides them during fullscreen games (Do Not Disturb). |
| F-19 | **Tray badge**: the tray icon shows how many games are frozen; the tooltip says it in words. Cards show how long a game has been paused and how much memory it holds (in total and in RAM). |
| F-14 | ~~Launchers see a frozen game as stopped.~~ **Not achievable on Windows** (M1 testing): launchers such as Steam track the game's own process, which still exists while frozen. Only a true save-and-exit (T3, Linux) can make a launcher see the game as closed. |

### 5.2 Power-off resume (v1)
| ID | Requirement |
|---|---|
| F-20 | **"Power off & keep games"** action (tray, window; CLI later): freeze all running games (hidden and muted, not evicted), then request OS hibernate. After power-on, games stay frozen and the window opens with a "Welcome back" notification. |
| F-21 | `qs doctor` and the settings page check that hibernate is available (the Windows app's settings show it and offer **Turn on hibernate**, which runs `powercfg /hibernate on` behind Windows' admin prompt). Windows: hiberfile enabled, `S4` supported. Linux: logind `CanHibernate`, swap ≥ RAM, and no kernel lockdown blocking hibernate. If it's unavailable, the UI explains how to enable it and the action is greyed out. |
| F-22 | On wake, sessions stay **frozen**, and the switcher opens so the user chooses what to resume. Nothing resumes unattended. |
| F-23 | **Freeze on sleep** (setting, default on): before the PC sleeps, running games are frozen in place (not hidden or evicted); on wake they are resumed automatically. "Running games" are tracked sessions plus the last fullscreen game seen in front (browsers, video players and the lock screen excluded). Games frozen for power-off (F-20) stay frozen. |
| F-24 | Warn before power-off when an online session is frozen ("will disconnect"). |

### 5.3 Capsule saves (v2, Linux)
| ID | Requirement |
|---|---|
| F-30 | Per-game opt-in "**Run in capsule**". Steam launch option `qs capsule run -- %command%` and a Heroic/Lutris wrapper set it up automatically. |
| F-31 | **Save** a running capsule to a named slot (default: auto-slot on suspend). The game keeps running afterwards, or is closed (configurable). |
| F-32 | **Restore** a slot, including after reboot: the game continues from the saved frame with input, audio and display working. |
| F-33 | Several slots per game (default 3), with thumbnail, timestamp and size. Slots can be deleted. Disk quota is configurable. |
| F-34 | Every save stores a manifest with the GPU model, driver version, kernel, Proton build, game build id and file hashes. Restore checks it and **refuses on mismatch** with a clear reason ("driver updated 550.90 → 560.12"). |
| F-35 | Steam auto-update is blocked for games that have saves (via an `appmanifest` `AutoUpdateBehavior` hint plus a warning). If game files change anyway, the save is marked stale. |
| F-36 | Network inside the capsule is isolated (own network namespace + user-mode NAT). On restore, all connections are closed and the game sees a disconnect. |
| F-37 | Gamepads appear inside the capsule as hot-pluggable virtual devices. They are unplugged before save and re-plugged after restore. |
| F-38 | Capsule-incompatible titles (anti-cheat, missing Vulkan features, unsupported APIs) are detected at launch and run normally (T1/T2) with an explanation. |

### 5.4 Switcher UI
| ID | Requirement |
|---|---|
| U-01 | Default freeze hotkey `Alt+F5`; pressing it with no game in front opens the window. Gamepad chord *View + Menu held 0.6 s* (planned). Both rebindable. |
| U-02 | Overlay shows a card per session: thumbnail, title, tier badge (T1 ⚡ / T2 💾), time suspended, RAM/VRAM held. |
| U-03 | Fully operable with keyboard, gamepad and mouse. Overlay open → first paint in ≤ 150 ms. |
| U-04 | Tray / status icon: session list, pause QuickSwitch, settings, panic resume. |
| U-05 | Per-game settings: never suspend, always evict, pin, slot priority. |
| U-06 | Warnings: online game, anti-cheat detected (suspend disabled), low disk for pagefile/swap. |

### 5.5 CLI (`qs`)
```
qs list                      # sessions, tiers, memory held
qs suspend <id|name|--fg>    # suspend (with --evict for T2)
qs resume  <id|name>
qs switch  <id|name>
qs close   <id|name> [--force]
qs adopt   <pid>             # manually add a running process tree
qs panic                     # thaw everything we ever froze
qs doctor                    # check cgroup v2, swap/pagefile, hibernate, permissions, portals, GPU
qs poweroff                  # freeze all sessions, then hibernate the PC

# v2, Linux
qs capsule run [--game <ref>] -- <cmd...>   # launch a game inside a capsule
qs capsule save <id|name> [--slot N] [--close]
qs capsule restore <game> [--slot N]
qs capsule slots [<game>]                    # list saves, sizes, compatibility
qs capsule rm <game> --slot N
```

## 6. Non-functional requirements (performance budget)

All numbers are **p95** on reference hardware (8-core CPU, 32 GB RAM, NVMe at 3 GB/s, discrete GPU) unless stated otherwise.

| ID | Metric | Target | Hard limit |
|---|---|---|---|
| P-01 | Agent idle CPU | < 0.05% of one core | 0.2% |
| P-02 | Agent RSS | < 12 MB | 25 MB |
| P-03 | Overlay RSS while hidden | 0 (process not resident) | — |
| P-04 | Overlay open → first frame | ≤ 150 ms | 300 ms |
| P-05 | Freeze latency (hotkey → all threads stopped) | ≤ 30 ms | 100 ms |
| P-06 | Thaw latency T1 → first new game frame | ≤ 100 ms | 250 ms |
| P-07 | Thaw latency T2, 6 GB working set | ≤ 3 s | 6 s |
| P-08 | Eviction throughput | ≥ 1.5 GB/s (NVMe) | — |
| P-09 | Frame-time impact on a running foreground game | 0 measurable (< 0.1 ms p99 delta) | 0.5 ms |
| P-10 | Agent cold start | ≤ 200 ms | 500 ms |
| P-11 | Binary size (agent, stripped) | ≤ 4 MB | 8 MB |
| P-12 | Power-off: action → hibernate begins | ≤ 1 s + OS time | 3 s |
| P-20 | Capsule FPS overhead vs. native (GPU-bound titles) | ≤ 10% | 20% |
| P-21 | Capsule added frame latency | ≤ 1 frame | 2 frames |
| P-22 | Capsule save, 8 GB RAM + 6 GB VRAM | ≤ 8 s | 15 s |
| P-23 | Capsule restore, same size → first frame | ≤ 10 s | 20 s |
| P-24 | Save file size (zstd), same size | ≤ 60% of raw | 80% |

P-20…P-24 are v2 targets and are re-baselined after the C0 spike (§11).

Design rules that follow from these budgets:
- **Event-driven only.** No polling loops while idle. The only timer is the memory-pressure check at 2 s, and only while ≥ 1 session is suspended.
- Agent does **no allocation on the hotkey path** beyond bounded pre-sized buffers.
- Thumbnail encode runs **after** freeze on a low-priority thread (frame captured before freeze).
- The overlay is a separate short-lived process, spawned on demand and pre-warmed only if the user enables it.

## 7. Reliability & safety requirements

| ID | Requirement |
|---|---|
| R-01 | Every freeze is written to a **journal** (fsync'd) *before* the freeze syscall. Every thaw is written after. |
| R-02 | On agent start: reconcile the journal against live processes, using a PID + start-time key to defeat PID reuse. Frozen orphans are thawed or re-adopted. |
| R-03 | A watchdog companion (Windows: service recovery action; Linux: `systemd` `ExecStopPost=qs panic --journal`) runs panic-resume if the agent dies. |
| R-04 | Never open a game process with memory read/write access. Required rights only: Windows `PROCESS_SUSPEND_RESUME | PROCESS_QUERY_(LIMITED_)INFORMATION | PROCESS_SET_QUOTA | PROCESS_SET_INFORMATION | SYNCHRONIZE`, plus `PROCESS_VM_OPERATION` for prefetch only (required by `PrefetchVirtualMemory`; it cannot read or write memory); Linux cgroup files + `process_madvise` via pidfd. |
| R-05 | Anti-cheat detection (EAC, BattlEye, Vanguard, FACEIT, nProtect, Ricochet, etc.) via loaded modules, drivers, and a signed blocklist. **Default: suspend refused** for detected titles. |
| R-06 | Refuse to freeze: system processes, PPL/protected processes, the compositor, audio server, our own processes, the Steam client. |
| R-07 | No network calls except an optional, off-by-default update check and blocklist fetch. No telemetry by default. |

## 8. Data & configuration

- Config: `%APPDATA%\QuickSwitch\config.toml` / `$XDG_CONFIG_HOME/quickswitch/config.toml`
- State DB + journal: `%LOCALAPPDATA%\QuickSwitch\` / `$XDG_STATE_HOME/quickswitch/`
- Screenshots: `shots\<id>.png` (full frame, for the resume cover) and `shots\<id>-thumb.png` (320 px wide) in the state folder, deleted with their session.
- M1.5 `config.toml` keys: `hotkey`, `resume_hotkey`, `evict_on_freeze`, `hide_frozen_windows`, `mute_frozen`, `notifications`, `freeze_on_sleep`, `manage_memory`, `start_with_windows`. The sample below is the long-term layout.

```toml
[general]
max_slots          = 4
auto_evict_after   = "5m"     # T1 → T2 after this long suspended
on_budget_exceeded = "ask"    # ask | evict | close_oldest
pause_on_battery   = false

[hotkeys]
switcher   = "Alt+F5"          # freeze the foreground game (M1: stored as top-level `hotkey`)
panic      = "Ctrl+Alt+Shift+Q"
gamepad    = "View+Menu:600ms"

[memory]
min_free_ram       = "2GiB"
min_free_vram      = "1GiB"
max_commit_percent = 90        # Windows commit charge ceiling

[power]
poweroff_enabled        = true
freeze_before_os_sleep  = false   # F-23

[capsule]                          # v2, Linux
slots_per_game   = 3
disk_quota       = "200GiB"
save_on_suspend  = true            # auto-slot when switching away
compression      = "zstd:3"
save_dir         = "~/.local/share/quickswitch/saves"

[games."eldenring.exe"]
policy = "never"               # never | allow | always_evict | pinned | capsule
```

Capsule saves: `$XDG_DATA_HOME/quickswitch/saves/<game>/<slot>/` (see ARCHITECTURE §14.7).

## 9. Compatibility caveats (shown in-app)

| Situation | Behaviour |
|---|---|
| Online / multiplayer | Allowed, warns "you'll probably be disconnected". |
| Kernel anti-cheat | Blocked by default; can't be overridden for titles on the ban-risk list. |
| Exclusive fullscreen (DX9/11) | Works. The game may re-create its swapchain on resume, which can cause a brief black frame. |
| Games using wall-clock delta time | May "fast-forward" physics once on resume. Known per-title quirks go in the compatibility DB. |
| Audio | Session muted before freeze to avoid buzz/loop; the audio stream may reset on resume. |
| Elevated (admin) games on Windows | Needs the optional elevated broker (§ARCH 6.3). |
| Wayland GNOME | No layer-shell: overlay is a normal top-level window; global hotkey via GlobalShortcuts portal. |
| Steam and other launchers | Keep showing a frozen game as **Running** (confirmed with Steam in M1): they track the game's own process. Don't press STOP, as it ends the frozen game. Resume from QuickSwitch instead. |
| Console-subsystem games via `qs-launch` | May hang at start on systems where Windows Terminal is the default console host (seen in M1 testing). Windowed games are unaffected. |
| Laptop sleep / hibernate | Fully compatible. Frozen games survive OS sleep and hibernate like any process. With F-23 on, the game you're playing is frozen for the sleep and resumed on wake. |
| Power-off resume with Secure Boot (Linux) | Many distros disable hibernate under kernel lockdown. `qs doctor` explains this; PO is unavailable there. |
| Power-off resume + Windows Update reboot | The reboot loses all sessions; the UI warns when an update reboot is pending. |
| Capsule restore after GPU/driver/Proton update | Refused (F-34). Save files are kept so the user can roll back the driver. |
| Capsule + anti-cheat | Never allowed. |
| Capsule + game uses OpenGL | Runs through Zink (GL-on-Vulkan) inside the capsule; compat varies per title. |
| Capsule + NVIDIA | Supported where the proprietary driver exposes the needed Vulkan features (§ARCH 14.4); otherwise falls back to T1/T2. |

## 10. Success metrics (v1 release gate)

- 50 most-played Steam titles from a non-anti-cheat test list: ≥ 90% resume correctly from T1 and ≥ 85% from T2. Correct means the game renders, accepts input and has audio within P-06 / P-07.
- 0 instances of "game left frozen" across a 1,000-cycle soak test with random agent kills.
- P-01…P-11 met on the reference Windows and Linux machines in CI perf runs.

## 11. Roadmap

| Milestone | Scope | Exit criteria |
|---|---|---|
| **M0 Spike** (2 wk) | `qs` CLI freeze/thaw/evict of a PID tree on both OSes | Manual resume of 5 real games works |
| **M1 Agent** (4 wk) | Agent daemon, IPC, journal, panic, CLI on IPC | Soak test: 0 stuck processes |
| **M1.5 Comfort** (Windows, done) | F-06, F-07, F-15…F-19, F-20…F-23: resume shortcut, last-frame thumbnails and resume cover, mute, notifications, tray badge, memory manager, freeze on sleep, power-off via hibernate | e2e script passes |
| **M2 Smarts** (4 wk) | Game detection, store scanners, memory budget, auto-evict, anti-cheat guard | Budget policy unit + integration tests |
| **M3 Switcher** (4 wk) | Overlay, thumbnails, hotkeys, gamepad, tray, audio mute, focus restore | P-04, P-06 met |
| **M3.5 Power-off** (1 wk) | F-20…F-24, hibernate capability checks, wake handling | 20 power-off/on cycles, 0 lost sessions |
| **M4 Hardening** (3 wk) | Compat DB, perf CI, installers (MSI / .deb / .rpm / Flatpak / AUR), docs | Release gate §10 |
| **v1.x** | gamescope/Steam Deck, per-game launch wrappers, Xbox-app titles | — |

**v2: Capsule (Linux).** These are parallel to v1.x and each has a go/no-go gate.

| Milestone | Scope | Exit criteria |
|---|---|---|
| **C0 Spike** (6 wk) | Vulkan sample app (vkcube, then a Godot demo) in a namespace capsule via Venus/vtest. CRIU dump/restore of the capsule plus manual GPU state replay. Measure FPS overhead. Pick the renderer base (§ARCH 14.4). | vkcube restores after reboot; overhead measured on AMD + NVIDIA. **Go/no-go for the program.** |
| **C1 GPU state** (10 wk) | `qs-vkstate` layer: object tracking, handle wrapping, resource readback, dependency-ordered replay, capture/replay addresses | 3 native Vulkan games restore correctly |
| **C2 Capsule services** (8 wk) | Capsule compositor + Xwayland, WSI forwarding + presenter, audio bridge, virtual gamepads, network ns, `qs-capsuled` reconnect | Input/audio/display work after restore |
| **C3 Proton** (8 wk) | DXVK/VKD3D-Proton in capsule, wineserver inside capsule, Steam launch wrapper | 10 Proton titles restore correctly |
| **C4 Product** (6 wk) | Slots UI, manifests + compat checks, quota, compression, save-on-suspend, perf CI for P-20…P-24 | v2 release gate: 25 titles ≥ 80% restore success |

### QS Launcher (console mode)

A full-screen, controller-first shell with Quick Resume built in, similar to Steam Big Picture.
It is a separate app (`QS Launcher.exe`) built on the same engine as the QuickSwitch tray app.
Exactly one of the two runs the engine at a time: starting one hands the engine over from the
other, and frozen games stay frozen across the switch.

**L1 (built, Windows):**

| ID | Requirement |
|---|---|
| L-01 | **Library.** Installed games from Steam (library folders + app manifests, fully installed only, tools filtered out), Epic (launcher manifests) and GOG (registry), plus manual entries in `library.toml`, which can also hide games. Cover art from Steam's library cache; a title card when there is none. Most recently played first. |
| L-02 | **Launching.** Steam and Epic games start through their store's URI (the store keeps running in the background); GOG and manual games start their exe. The launcher waits up to 3 minutes for a window from a process inside the game's install folder, tracks it as a session and steps aside. Starting a game freezes the one that is running, like a console. |
| L-03 | **Quick Resume row.** Games QuickSwitch knows (running or frozen) appear above the library with their screenshot (or the store banner) and Playing / Paused time. A resumes or switches; X closes (press twice). |
| L-04 | **Guide button.** Xbox/Guide button (via `XInputGetStateEx`), View + Menu held, or the freeze shortcut (Alt+F5) over a game freezes it in place (screenshot and mute, no hiding, no eviction) and opens a side panel: Resume, Home, Close, switch to another Quick Resume game, Power off. Guide or B again resumes. A game started outside the launcher is adopted if it is in the library. |
| L-05 | **Home from a game.** The game leaves the screen like with the freeze shortcut (hidden, moved to disk per settings), keeping the panel's screenshot, and the library comes up. |
| L-06 | **Controls.** Controller (d-pad or left stick with repeat, A, B, X, Y), keyboard (arrows, Enter, Esc, Delete, F1) and mouse all work. Alt+F6 resumes the last game. |
| L-07 | **Settings.** Start QS Launcher at sign-in instead of the tray app (one Run value, either app), refresh library, edit `library.toml`, power off and keep my games, exit to desktop (hide; Guide brings it back), switch to the QuickSwitch tray app. |
| L-08 | **Gets out of the way.** Started while a game is in front (for example from a shortcut), it stays hidden until Guide. Alt+F4 hides it. |
| L-09 | **Console mode.** While QS Launcher is in charge the taskbar is hidden (on every monitor, re-hidden if Explorer shows it). Power menu (top right, or B): Return to desktop (taskbar back; Home brings console mode back), Sleep, Power off and keep my games, Restart, Shut down. The taskbar comes back on every exit path: handover, crash, restart/shut down, and the tray app shows it at start. |
| L-10 | **No desktop in between.** Resuming from Home zooms from the card into the game's full last frame; leaving the panel slides it away over the frame. The launcher stays topmost until the engine has thawed the game, shown its windows and given it focus, then hides. The game under the panel is never moved to disk by the memory manager. |
| L-11 | **Look.** Selected game's Steam hero art and logo behind Home, cross-fading; ambient light in the art's colour; tiles grow, glow in their own colour and catch a light sweep when selected; staggered entrance; console-style button hints; Segoe UI Variable and Segoe Fluent Icons. |
| L-12 | **Input safety.** Controller presses reach Home only while the launcher is the foreground window (the panel and resume screen always); presses from before the screen changed, or older than 0.6 s, are dropped. Focus follows the game, not the tile position, when rows reorder. Playing a library game that is already running untracked adopts it instead of starting a second copy; a cancelled launch is still tracked; Close also ends the game's Job processes and any process running from its install folder. |
| L-13 | **Like a console.** "Stay behind games" (on by default; Settings): in console mode the launcher stays full screen just behind the game instead of hiding, so the desktop never shows. While a game is in front, any other running game is paused; if the game in front closes or crashes, Home comes back and takes focus. The mouse pointer hides while the controller is in use. A game without art shows a plain background. |
| L-14 | **Home and Library.** Home is the paused game (Quick Resume) and Quick picks: the 10 most recently played installed games, then an "All games" tile. The Library (View, or F3) is every game in a grid: installed games from Steam, Epic, GOG and `library.toml`, plus Steam games this account has started before but that aren't installed (Steam's license list is encrypted, so a game bought but never started shows once it has been started or installed). Filters (LB/RB, or the chips): Installed, All, Not installed, then genres. View sorts by recently played or A to Z. Search (Y) uses an on-screen keyboard (A types, X deletes, Y space, B done); a real keyboard types too. |
| L-15 | **Installs.** A on a Steam game that isn't installed opens Steam's install dialog with the controller working as a mouse; once the download starts, Home comes back. Downloads show on Home and on the game's tile with their progress (counted from what Steam writes to disk, since Steam saves no progress until the end), and a message (plus a Windows notification) says when the game is ready. Steam updates show only while Steam is downloading them. |
| L-16 | **Quick settings** in Settings and the Guide panel: sound output (switch between outputs such as the TV and the speakers), volume (left/right, A mutes), brightness (dims the screen the launcher is on, TVs included; not in HDR) and the controller mouse. |
| L-17 | **Controller mouse.** Left stick moves the pointer, A clicks, B right-clicks, right stick scrolls, Y opens Windows' on-screen keyboard (for a store's sign-in). Guide turns it off. It turns on by itself for a store's window (X while a game starts, installs) and off when a game comes to the front. The controller's battery shows next to the clock. |
**Known limits.** Windows Game Bar also opens on the Guide button: turn off "Open Game Bar using this
button on a controller" in Settings > Gaming > Game Bar. Steam Input may take the Guide button in
Steam games (use View + Menu). The panel is a normal topmost window, so it can't show over
exclusive-fullscreen games (most games use borderless or flip-model fullscreen today).

**Later:** Heroic, Lutris and Xbox app libraries; the Linux version as its own gamescope session;
per-game settings from the panel; search and sort.

### To do: more features

Not designed in detail yet. Roughly in order of value for effort.

| Feature | What it does | Notes |
|---|---|---|
| **Anti-cheat guard** | Detects EasyAntiCheat, BattlEye, Vanguard, Ricochet and similar, and refuses to freeze those games | Protects players from bans. Detect by loaded modules, services and known install paths. Part of M2. |
| **Controller shortcut** | Freeze and resume with a button combo (for example holding View + Menu) | XInput / Windows.Gaming.Input polling on Windows, evdev on Linux. Works without the Guide button, and carries over to QS Launcher. |
| **Auto-freeze when you step away** | Freezes the game when the PC locks, or after the keyboard, mouse and controller are idle for a while | `WTS_SESSION_LOCK` notifications plus `GetLastInputInfo`; idle time configurable, off by default. |
| **Battery saver** | On battery, freezes a game you switched away from (Alt+Tab), so it doesn't keep rendering in the background | Unfreezes when you switch back. Laptops only; uses the power-source notifications. |
| **Play time** | Total and per-session play time per game, counting only time actually played, not time frozen | Stored with the session list; shown on cards. |
| **Game profiles** | Per-game settings: never evict, always mute, a custom shortcut, "breaks when frozen" | Keyed by executable path. |
| **Instant replay** | Keeps the last 30 seconds of gameplay, ready to save as a clip | Lower priority: Windows Game Bar and GPU vendors' apps already do this. |
| **Compatibility list** | Players report "works / flickers / crashes on resume" per game; QuickSwitch warns before freezing a game known to break | Needs an online service, so it comes last. |
