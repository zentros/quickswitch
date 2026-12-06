# QuickSwitch — Software Architecture

> Status: Draft v0.2 · 2026-12-06 · Requirements live in [SPEC.md](SPEC.md) (IDs like F-03, P-05, R-01 refer to it).

---

## 1. System overview

```
┌──────────────────────────── user session ─────────────────────────────┐
│                                                                        │
│  ┌──────────────┐   IPC (named pipe / UDS, postcard frames)            │
│  │ qs-overlay   │◄───────────────────────┐                             │
│  │ (on demand)  │                        │                             │
│  └──────────────┘                        │                             │
│  ┌──────────────┐                 ┌──────┴───────────────────────────┐ │
│  │ qs (CLI)     │◄───────────────►│            qs-agent              │ │
│  └──────────────┘                 │  ┌────────────┐ ┌──────────────┐ │ │
│  ┌──────────────┐                 │  │ Session    │ │ Policy /     │ │ │
│  │ tray icon    │◄───────────────►│  │ Manager    │◄┤ Budget       │ │ │
│  │ (in agent)   │                 │  │ (actor)    │ │ Engine       │ │ │
│  └──────────────┘                 │  └─────┬──────┘ └──────▲───────┘ │ │
│                                   │        │               │         │ │
│     hotkeys / gamepad ───────────►│  ┌─────▼──────┐ ┌──────┴───────┐ │ │
│                                   │  │ Platform   │ │ Monitors     │ │ │
│                                   │  │ backend    │ │ (proc, mem,  │ │ │
│                                   │  │ (trait)    │ │  gpu, focus) │ │ │
│                                   │  └─────┬──────┘ └──────────────┘ │ │
│                                   │  ┌─────▼──────┐ ┌──────────────┐ │ │
│                                   │  │ Journal +  │ │ Detector     │ │ │
│                                   │  │ Store      │ │ (stores, AC) │ │ │
│                                   │  └────────────┘ └──────────────┘ │ │
│                                   └──────────────┬───────────────────┘ │
│                                                  │ (optional, Windows) │
│                                         ┌────────▼────────┐            │
│                                         │ qs-broker       │ elevated   │
│                                         │ (svc, SYSTEM)   │ games only │
│                                         └─────────────────┘            │
└────────────────────────────────────────────────────────────────────────┘
                 │ OS primitives
   Windows: NtSuspendProcess, Job Objects, EmptyWorkingSet, PrefetchVirtualMemory,
            WinEvent hooks, WGC capture, WASAPI session volume
   Linux:   cgroup v2 freezer + memory.reclaim, pidfd, process_madvise,
            systemd D-Bus scopes, PipeWire/portals, DRM fdinfo
```

**Principles**
1. **One small, unprivileged, event-driven agent per user.** All logic lives here. The UI processes are thin clients.
2. **Platform code behind one trait.** Domain logic (`qs-core`) has zero `cfg(target_os)`.
3. **Journal before syscall.** QuickSwitch must never be the reason a game stays frozen (R-01..R-03).
4. **No injection, minimum handle rights** (R-04). This also keeps us compatible with anti-cheat by staying out of its way.

---

## 2. Cargo workspace

```
quickswitch/
├── Cargo.toml                 # [workspace], shared lints, profile.release
├── crates/
│   ├── qs-core/               # domain: Session, StateMachine, Policy, Budget  (no_std-friendly, no IO)
│   ├── qs-platform/           # trait ProcessBackend + shared types (ProcKey, MemStats…)
│   ├── qs-platform-windows/   # impl via `windows` / `windows-sys`
│   ├── qs-platform-linux/     # impl via `rustix`, `zbus`, `procfs`
│   ├── qs-detect/             # store library scanners, heuristics, anti-cheat guard, compat DB
│   ├── qs-store/              # journal (append-only) + state DB (redb) + thumbnails
│   ├── qs-ipc/                # protocol types, framing, client + server transports
│   ├── qs-capture/            # thumbnail capture (WGC / PipeWire portal / X11)
│   ├── qs-input/              # global hotkeys + gamepad chord
│   ├── qs-testkit/            # fake-game binary, fault injection, latency harness
│   │   ── v2 capsule (Linux only, cargo feature `capsule`) ──
│   ├── qs-capsule/            # capsule manager: namespaces, rootfs, save/restore orchestration, manifests
│   ├── qs-vkstate/            # Vulkan layer (cdylib): handle wrapping, object graph, serialize/replay
│   ├── qs-wsi/                # Vulkan layer (cdylib) inside capsule: surface/swapchain → presenter
│   └── qs-qsg/                # GPU save-file format (chunked, zstd, CRC), versioned
├── bins/
│   ├── qs-agent/              # daemon + tray
│   ├── qs-overlay/            # switcher UI (egui + wgpu)
│   ├── qs/                    # CLI (clap)
│   ├── qs-broker/             # optional elevated Windows service
│   ├── qs-renderer/           # v2: Venus render server host + presenter + audio out
│   ├── qs-capsuled/           # v2: in-capsule broker, owns all outward sockets
│   ├── qs-cwm/                # v2: headless software Wayland compositor (smithay)
│   └── qs-criu-helper/        # v2: root D-Bus service, fixed-argument CRIU runner
└── packaging/  (wix/, deb/, rpm/, flatpak/, aur/, systemd/)
```

Dependency direction is strictly downward:
`bins → qs-detect / qs-store / qs-ipc / qs-capture / qs-input → qs-platform-* → qs-platform → qs-core`.

### Key crates

| Concern | Crate | Why |
|---|---|---|
| Async runtime | `tokio` (rt, `current_thread` in agent) | One thread is enough; blocking OS calls go to a 2-thread `spawn_blocking` pool |
| Windows API | `windows` / `windows-sys` | Official, zero-cost bindings |
| Linux syscalls | `rustix` | Safe, no libc overhead, pidfd + process_madvise |
| systemd / portals | `zbus`, `ashpd` | Pure-Rust D-Bus |
| Serialization (IPC) | `serde` + `postcard` | Tiny, fast, no-alloc decode |
| State DB | `redb` | Pure Rust, ACID, mmap, ~zero idle cost |
| Config | `toml` + `serde` | |
| UI | `egui` + `eframe` (wgpu backend) | Fast first paint, gamepad-friendly immediate mode, one codebase |
| Tray | `tray-icon` + `muda` | Cross-platform |
| Hotkeys | `global-hotkey` (Win/X11), `ashpd` GlobalShortcuts (Wayland) | |
| Gamepad | `gilrs` | XInput / evdev |
| Image encode | `image` + `webp` | Thumbnails |
| Logging | `tracing` + `tracing-appender` (ring buffer + rolling file) | |
| Errors | `thiserror` in libs, `anyhow` in bins | |
| Tests | `proptest`, `insta`, `criterion` |
| Vulkan (v2) | `ash` | Raw, zero-overhead bindings for the layers and renderer |
| Compositor (v2) | `smithay` | Headless Wayland compositor for qs-cwm |
| Namespaces (v2) | `rustix` (`unshare`, `pivot_root`, `mount_setattr`) | No container runtime dependency |
| Compression (v2) | `zstd` (multi-threaded) | Save files |
| External C deps (v2) | CRIU ≥ 4.0, virglrenderer (vkr), Mesa Venus, `pasta` (passt) | Packaged as distro deps or bundled in the capsule runtime | |

`profile.release`: `lto = "fat"`, `codegen-units = 1`, `panic = "abort"` for the overlay only. The **agent keeps `unwind`**, so a panic in one task can be caught and the panic-resume path still runs. Add `strip = true` and `opt-level = 3`.

---

## 3. Domain model (`qs-core`)

```rust
/// Stable identity of a process that defeats PID reuse.
pub struct ProcKey { pub pid: u32, pub start_time: u64 }   // FILETIME / /proc/<pid>/stat starttime

pub struct Session {
    pub id: SessionId,             // ULID
    pub game: GameRef,             // store + app id, or exe path hash
    pub title: String,
    pub root: ProcKey,
    pub group: GroupHandle,        // opaque: Job Object / cgroup path
    pub state: SessionState,
    pub tier: Tier,                // Freeze | FreezeEvict
    pub pinned: bool,
    pub last_active: Instant,
    pub suspended_at: Option<SystemTime>,
    pub mem: MemSnapshot,          // private bytes, working set, swapped, vram
    pub flags: SessionFlags,       // ONLINE | ANTICHEAT | ELEVATED | WAYLAND_NOFOCUS …
}
```

### 3.1 State machine

```
              adopt                 suspend()                    evict()
 [Detected] ───────► [Running] ─────────────► [Frozen] ─────────────────► [Evicted]
                        ▲  ▲                    │  │                         │
                        │  └──── thaw() ────────┘  └── close() ──┐           │
                        │                                        ▼           │
                        └──────────── prefetch()+thaw() ──── [Closing] ◄─────┘
                                                                 │
     any state ── process exited ──────────────────────────► [Gone]
     any state ── anti-cheat detected ─────────────────────► [Blocked] (never frozen)
```

Transitional states (`Freezing`, `Evicting`, `Thawing`) exist internally so the actor can reject conflicting commands. `qs-core::transition(state, event) -> Result<(State, Vec<Effect>)>` is a **pure function**. Effects such as `Journal(Freeze)`, `MuteAudio`, `Freeze(group)` and `CaptureThumb` are executed by the agent. That keeps the core fully unit- and property-testable.

### 3.2 Budget / policy engine

Runs (a) on every state change and (b) every 2 s while ≥ 1 session is suspended (P-01):

```
inputs : free_ram, commit_used/limit (Win), swap_free, per-session {rss, swapped, vram}, free_vram
rules  :
  1. Frozen longer than auto_evict_after            → Evict
  2. free_ram < min_free_ram                         → Evict oldest unpinned Frozen (LRU)
  3. free_vram < min_free_vram                       → flag; suggest closing oldest (VRAM can't be evicted by us)
  4. commit > max_commit_percent (Windows)           → paging does NOT reduce commit → ask to close
  5. sessions > max_slots                            → per on_budget_exceeded: ask | evict | close_oldest
```

Output is a list of `PolicyAction`s that go back to the session actor. Policy never acts directly.

---

## 4. Platform abstraction (`qs-platform`)

```rust
pub trait ProcessBackend: Send + Sync + 'static {
    /// Put a process tree under our tracking (Job Object / cgroup scope).
    fn adopt(&self, root: ProcKey, opts: AdoptOpts) -> Result<GroupHandle>;
    fn members(&self, g: &GroupHandle) -> Result<SmallVec<[ProcKey; 8]>>;

    fn freeze(&self, g: &GroupHandle) -> Result<FreezeReport>;   // must be idempotent
    fn thaw(&self, g: &GroupHandle) -> Result<()>;               // must be idempotent
    fn evict(&self, g: &GroupHandle, hint: EvictHint) -> Result<EvictReport>;
    fn prefetch(&self, g: &GroupHandle, budget: Bytes) -> Result<PrefetchReport>;

    fn mem_stats(&self, g: &GroupHandle) -> Result<MemSnapshot>;
    fn system_mem(&self) -> Result<SystemMem>;

    fn audio_mute(&self, g: &GroupHandle, mute: bool) -> Result<()>;
    fn focus(&self, g: &GroupHandle) -> Result<FocusOutcome>;
    fn graceful_close(&self, g: &GroupHandle) -> Result<()>;
    fn kill(&self, g: &GroupHandle) -> Result<()>;

    fn watch_exit(&self, root: ProcKey) -> BoxStream<'static, ExitEvent>;
    fn watch_foreground(&self) -> BoxStream<'static, ForegroundEvent>;
    fn watch_process_start(&self) -> BoxStream<'static, ProcStart>;
}
```

### 4.1 Windows backend

| Operation | Mechanism | Notes |
|---|---|---|
| **adopt** | Create a Job Object, `AssignProcessToJobObject` on root + existing descendants (found via a `CreateToolhelp32Snapshot` walk). New children inherit the job automatically. | Nested jobs work on Win8+. If the game already sits in a non-nestable job (rare), fall back to tree-walk tracking. |
| **freeze** | `NtSuspendProcess` on every member (ntdll, stable since XP, widely used). Re-walk the job's PID list (`QueryInformationJobObject(JobObjectBasicProcessIdList)`) until it's stable, to catch processes spawned during the freeze. | Suspend counts stack, so thaw does exactly one `NtResumeProcess` per journaled freeze. Fallback: per-thread `SuspendThread` loop. |
| **thaw** | `NtResumeProcess` per member. | |
| **evict** | `SetProcessWorkingSetSizeEx(h, -1, -1)` (same effect as `EmptyWorkingSet`) per member. Modified pages are written to the pagefile by the memory manager. Optional: lower the memory priority to `MEMORY_PRIORITY_VERY_LOW` via `SetProcessInformation(ProcessMemoryPriority)` **before** trimming, so the pages are reclaimed first. | Commit charge is **not** reduced (rule 4 above). |
| **prefetch** | Read VA ranges with `VirtualQueryEx` (needs `PROCESS_QUERY_INFORMATION`), then call `PrefetchVirtualMemory(hProcess, ranges)` in 256 MB batches, hottest first. Restore memory priority to normal. | Async I/O issued by the kernel, so the target queue depth stays high and NVMe is used fully. |
| **mem_stats** | `GetProcessMemoryInfo` (`PROCESS_MEMORY_COUNTERS_EX2`); VRAM via PDH `\GPU Process Memory(pid_*)\Dedicated Usage`. | Query PDH lazily, only when the overlay is open or for policy. |
| **audio_mute** | `IMMDeviceEnumerator` → every active render endpoint → `IAudioSessionManager2` → enumerate sessions → match PID (`IAudioSessionControl2::GetProcessId`) → `ISimpleAudioVolume::SetMute`. | M1.5: `audio.rs`, runs on the calling thread after joining the MTA. |
| **focus** | `AllowSetForegroundWindow` + `SetForegroundWindow` on the top-level window; if Windows refuses, use the `AttachThreadInput` fallback with the current foreground thread. | |
| **watch_foreground** | `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` on a message-loop thread → channel. | Zero idle cost. |
| **watch_process_start** | WMI `__InstanceCreationEvent` is too heavy. Use **ETW** `Microsoft-Windows-Kernel-Process` instead (needs admin) when the broker is present. Otherwise use foreground events: a new foreground window owned by an unknown exe triggers detection. | |
| **watch_exit** | `RegisterWaitForSingleObject` on the process handle. | |
| **capture** | M1.5: GDI `BitBlt` from the screen DC over the window's client rect, before the window is hidden. The game is in front when the freeze shortcut is pressed, so the screen holds its last frame; this also works for flip-model DirectX swapchains, which `PrintWindow` often returns black. | Later: `Windows.Graphics.Capture` of the HWND for games not in front (border suppressed with `IsBorderRequired = false`). |

**Required handle rights:** `PROCESS_SUSPEND_RESUME | PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA | PROCESS_SET_INFORMATION | SYNCHRONIZE`, plus `PROCESS_VM_OPERATION` for prefetch only (verified in M0: `PrefetchVirtualMemory` fails without it). No `VM_READ`/`VM_WRITE`/`CREATE_THREAD`, ever.

### 4.2 Linux backend

| Operation | Mechanism | Notes |
|---|---|---|
| **adopt** | Call systemd `StartTransientUnit` over the user bus: a scope `qs-<session>.scope` under `app.slice` with `PIDs=[root + descendants]` and `Delegate=yes`. Children inherit the cgroup automatically. | No root needed: the user manager owns the user's cgroup subtree. Proton: adopt the `reaper` subtree, **excluding** a shared `wineserver` (Steam uses one prefix per game, so it's usually inside). |
| **freeze** | `echo 1 > cgroup.freeze`, then wait for `cgroup.events: frozen 1` (inotify on `cgroup.events`, no polling). | Atomic for the whole tree, including newly forked children. The cgroup v2 freezer is the cleanest primitive on any OS. |
| **thaw** | `echo 0 > cgroup.freeze`. | |
| **evict** | `echo <bytes> > memory.reclaim` on the scope (5.19+) pushes the scope's pages to zswap/zram/disk swap. Per-process fallback: `process_madvise(pidfd, iov, MADV_PAGEOUT)` over `/proc/pid/maps` ranges. | `qs doctor` warns when there's no swap. Without swap only file-backed pages can go. |
| **prefetch** | `process_madvise(pidfd, ranges, MADV_WILLNEED)`, hottest VMAs first (heap, then anon, then file). Set `memory.low` temporarily to protect the scope. | WILLNEED on anon swapped pages triggers swap-in readahead. |
| **mem_stats** | `memory.current`, `memory.swap.current`, `memory.stat`; VRAM from `/proc/<pid>/fdinfo/*` `drm-memory-vram:` (amdgpu, i915/xe, nouveau; NVIDIA ≥ 550 via NVML fallback). | |
| **audio_mute** | PipeWire: match `application.process.id` on stream nodes → set `mute` via `pipewire-rs`. PulseAudio fallback: `libpulse` sink-input mute. | |
| **focus** | X11: `_NET_ACTIVE_WINDOW` client message. Wayland: `xdg-activation` token from the overlay surface, handed to the game window. KWin/wlroots honor it; GNOME may just flash the window ("Wayland-nofocus" flag → UI tells the user). | |
| **watch_exit** | `pidfd_open` + `AsyncFd` (epoll readable on exit). | |
| **watch_process_start** | The user-level path needs no root: watch `inotify` on the Steam/Heroic/Lutris launch logs plus foreground-window changes. Optional: the netlink proc connector when `CAP_NET_ADMIN` is granted to the agent binary. | |
| **capture** | X11: `XGetImage`/`xcb` of the window. Wayland: `ashpd` ScreenCast portal (one-time user consent, persisted via `restore_token`) → PipeWire single frame. | |

### 4.3 Power-off resume (PO, v1)

The simplest way to make games survive power-off is to let the OS save **all** of RAM. QuickSwitch only has to ensure everything is frozen first and to handle wake-up well.

```
qs poweroff ──► SessionActor:
   1. refuse if !can_hibernate()            (checked at startup + on power-config change)
   2. for each Running session: suspend()   (T1, journaled — no evict: hibernate writes RAM anyway,
                                             and evicting first would only add pagefile I/O)
   3. Journal(PowerOff{sessions})
   4. backend.hibernate()
   on wake  ──► Journal(Woke) → sessions stay Frozen → open switcher (F-22)
```

| | Windows | Linux |
|---|---|---|
| Capability | `GetPwrCapabilities` → `SystemS4 && HiberFilePresent` | logind `CanHibernate` == `yes` (it already checks swap size and lockdown) |
| Trigger | `SetSuspendState(Hibernate=TRUE, Force=FALSE, DisableWakeEvent=FALSE)` (needs `SeShutdownPrivilege`, which a normal user has) | logind `org.freedesktop.login1.Manager.Hibernate(interactive=true)` over the system bus |
| Wake detection | `PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK)`: `PBT_APMRESUMEAUTOMATIC` (no window needed; also fires on Modern Standby) | logind `PrepareForSleep(false)` signal |
| Pre-sleep hook (F-23) | Same callback, `PBT_APMSUSPEND`: freeze in place within Windows' ~2 s budget | logind **delay inhibitor lock** (`Inhibit("sleep", …, "delay")`): freeze, then release the lock |
| Pending-update warning | `HKLM\…\WindowsUpdate\Auto Update\RebootRequired` exists | `/run/reboot-required` (Debian family) or `needs-restarting -r` |

`ProcessBackend` gains `fn can_hibernate(&self) -> HibernateSupport` and `fn hibernate(&self) -> Result<()>`. Windows Fast Startup is unaffected, because it only hibernates the kernel session, not user processes.

### 4.3.1 M1.5 implementation notes (Windows app)

- `qs-platform-windows::system`: memory status (`GlobalMemoryStatusEx`), window capture, `covers_monitor`, power callbacks, `hibernate_available` / `hibernate`. `audio`: per-PID mute.
- The app's `Core` freezes for one of three reasons (`Why`): **Hotkey** (screenshot, hide, mute, evict per settings), **Sleep** (mute only; frozen in place and resumed on wake) and **PowerOff** (hide and mute, then hibernate with the core unlocked so the sleep callback can run).
- "Running games" for sleep and power-off are the tracked sessions plus the last fullscreen app seen in front by the 3 s tick, minus the deny list and a not-a-game list (browsers, video players, lock screen).
- **Memory manager** (in the 3 s tick): RAM ≥ 85% → evict the oldest frozen game still in RAM; commit nearly exhausted → offer to close the oldest unpinned frozen game (banner + notification, snooze 10 min). `qs-launch` gets the same offer in `Reply::Spawn { make_room }` and asks with a message box before starting a new game.
- **Resume cover** (`cover.rs`): a topmost, layered, click-through, no-activate popup over the window's client rect, painted with the full-size last frame on its own thread; it fades out once the game is thawed, shown and focused.
- **Tray** runs on its own thread with its own message loop, so the badge updates while the egui window is hidden. Notifications use WinRT toasts under an AppUserModelID registered in HKCU.

### 4.3.2 QS Launcher (Windows)

- **Shared engine.** `crates/qs-engine` holds everything both apps need: `Core` (sessions,
  freeze/resume, memory manager, sleep and power-off), screenshots, the resume cover, toasts, the
  qs-launch pipe server and the sign-in Run value. The apps only add UI. Each app has its own
  single-instance mutex (`Local\QuickSwitch-app`, `Local\QS-Launcher-app`); the engine has
  `Local\QuickSwitch-engine`. A starting app that can't take the engine mutex sends `Handover` on
  the pipe; the owner replies and exits without resuming anything (sessions are saved after every
  change), and the new app loads them.
- **Freeze reasons.** `Why::Panel` freezes in place (screenshot, mute; no hiding, no eviction) so
  the panel can draw over the game and controller input can't reach it. `Why::Home` then hides
  and evicts like the shortcut, keeping the panel's screenshot.
- **Library** (`crates/qs-library`). Steam: `libraryfolders.vdf` + `appmanifest_*.acf` (own
  KeyValues reader), installed when `StateFlags & 4`, art from `appcache/librarycache/<appid>/`.
  Epic: `.item` manifests under ProgramData. GOG: `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games`.
  Manual and hidden entries: `library.toml` in the config folder.
- **Finding a started game.** Store URIs don't give a pid, so after starting a game the launcher
  polls visible top-level windows every 500 ms for one whose process exe is inside the game's
  install folder, then `Core::track`s that pid (a Job Object when possible, so child processes
  are included). Games started elsewhere are adopted the same way when Guide is pressed.
- **Input.** A thread polls XInput slots at 60 Hz (`XInputGetStateEx`, ordinal 100 of
  `xinput1_4.dll`, for the Guide bit; `XInputGetState` fallback); unplugged slots once a second.
  Guide is handled on that thread because the window may be hidden and not drawing; other buttons
  go to the UI only while it shows.
- **Window.** One borderless eframe window moved with `SetWindowPos`: monitor-sized for Home,
  a topmost strip on the right (27% wide, at least 440 px) for the panel, hidden otherwise.

### 4.4 T3 capsule saves

Full-state, reboot-proof saves are a separate subsystem with its own processes. See **§14**.

---

## 5. Agent internals (`qs-agent`)

### 5.1 Concurrency model: a single-owner actor

```
                ┌─────────────────────── tokio current_thread ───────────────────────┐
 IPC server ───►│                                                                     │
 Hotkeys    ───►│   mpsc<Command>  ──►  SessionActor (owns ALL mutable state)         │
 Monitors   ───►│                        │   ├─ qs-core::transition() (pure)          │
 Policy tick───►│                        │   ├─ Effects → EffectRunner                 │
                │                        ▼   └─ broadcast<Event> → IPC subscribers     │
                │                  EffectRunner ── spawn_blocking (2 threads) ──► OS   │
                └─────────────────────────────────────────────────────────────────────┘
 Dedicated OS threads: Win message loop (WinEvent hook, tray, hotkeys), COM audio thread,
                       gilrs poll thread (sleeps on OS events, only while gamepad attached)
```

- No locks around session state: only the actor touches it.
- The effect order for **suspend** is fixed and journaled:
  `CaptureThumb(fg) → Journal(FreezeIntent) → MuteAudio → Freeze → Journal(Frozen) → [Evict later]`.
- **resume:** `Prefetch (T2 only, awaits ≥ 70% or 2 s) → Thaw → Journal(Thawed) → Unmute → Focus`.
- **switch:** suspend(current) and prefetch(target) run **concurrently**, then thaw(target). That hides most of the T2 latency behind the freeze.

### 5.2 Hotkey fast path (P-05)

The hotkey fires on the message-loop thread and sends `Command::ToggleSwitcher` over the channel. The actor freezes nothing yet: it **spawns the overlay** and pushes a pre-built `SessionList` snapshot to it. Freeze happens only once the user picks a target, or immediately if `freeze_on_open = true`, which feels more like Xbox because the game pauses as the overlay appears.

### 5.3 Journal & crash safety (`qs-store`)

- Append-only file `journal.bin`: fixed 64-byte records `{seq, op, ProcKey, group_id, crc32}`, `fsync` after Freeze/Thaw records (one fsync is ≈ 50–200 µs on NVMe, within budget).
- Compacted on clean shutdown.
- **Startup reconcile:** for every `FreezeIntent`/`Frozen` without a matching `Thawed`:
  - process alive + same `start_time`: re-adopt as a Frozen session, or thaw if `reconcile = "thaw"` (default).
  - process gone or PID reused: drop the record.
- **Watchdog:**
  - Windows: the agent is launched by a tiny `qs-agent.exe --supervise` parent (≈ 1 MB). If the child dies abnormally, the supervisor runs `panic` from the journal and restarts the child.
  - Linux: `qs-agent.service` (user) with `ExecStopPost=/usr/bin/qs panic --from-journal` and `Restart=on-failure`. As a bonus, cgroup scopes outlive the agent, so `qs panic` just writes `cgroup.freeze = 0` on every `qs-*.scope`.

### 5.4 State DB

`redb` tables: `sessions`, `games` (detected library + per-game policy), `compat` (known quirks), `stats` (resume latency histogram, local only). Thumbnails are files named `<session-ulid>.webp`.

---

## 6. IPC (`qs-ipc`)

### 6.1 Transport
| | Endpoint | Access control |
|---|---|---|
| Windows | Named pipe `\\.\pipe\quickswitch-<user-SID>` | DACL: current user SID only; `PIPE_REJECT_REMOTE_CLIENTS` |
| Linux | `$XDG_RUNTIME_DIR/quickswitch.sock` (mode 0600) | `SO_PEERCRED` uid check |

### 6.2 Protocol
Length-prefixed (`u32 LE`) postcard frames. First frame is `Hello { proto: u16, client: ClientKind }`, and the server rejects major-version mismatch.

```rust
enum Request {
    List, Subscribe,
    Suspend { target: Target, evict: bool },
    Resume  { id: SessionId },
    Switch  { id: SessionId },
    Close   { id: SessionId, force: bool },
    Adopt   { pid: u32 },
    SetPolicy { game: GameRef, policy: GamePolicy },
    Panic,
    Doctor,
}
enum Event {
    SessionAdded(SessionView), SessionChanged(SessionView), SessionRemoved(SessionId),
    BudgetWarning(BudgetWarning), AskUser(Prompt), Toast(Toast),
}
```
`SessionView` is a read-only DTO, so the UI never sees `GroupHandle`s.

### 6.3 Optional elevated broker (Windows)

Needed only for (a) games running elevated and (b) ETW process-start detection. It's a Windows service running as `LocalSystem` that exposes a **separate** pipe accepting only the agent binary. The agent authenticates the pipe server (`GetNamedPipeServerProcessId` + Authenticode check), and the broker checks its client the same way. The broker implements a narrow command set: `freeze/thaw/evict/prefetch(pid, start_time)`. It refuses PPL processes, services and `session 0`. Installed only when the user ticks "support games that run as administrator".

---

### 6.4 Launcher stub (`qs-launch`, Windows, M1)

QuickSwitch desktop shortcuts start `qs-launch.exe <game command>` instead of the game:

```
qs-launch ──Launch{exe}──► app
   ◄── Resumed{pid}   (a session for that exe exists → app thaws, shows and focuses it)
   ◄── Spawn          (none → stub CreateProcess(CREATE_SUSPENDED), inheriting its env/cwd)
qs-launch ──Register{pid, exe}──► app   (app assigns pid to a tracking Job Object) ◄── Ok
stub resumes the game, then waits for:  game exit → exit(code)   |   Detach (game frozen) → exit(0)
```

- Placing the stub in front of a launcher's command (e.g. a Steam launch option) does **not** make the launcher see a frozen game as stopped: Steam tracks the game's own process, which still exists while frozen (verified in M1). The stub is therefore only used behind QuickSwitch's own shortcuts.
- The stub holds the foreground right that comes with the user's click; it calls `AllowSetForegroundWindow(ASFW_ANY)` and also focuses the resumed window itself, because the app usually isn't allowed to.
- The Job Object only *tracks* processes (no limits, no kill-on-close), so children survive a launcher that exits early and QuickSwitch restarts never touch the game.
- Sessions (exe, process keys, hidden windows) persist in `sessions.json`, so a frozen game can be resumed after QuickSwitch restarts.

## 7. Detection & safety (`qs-detect`)

```
ProcStart / Foreground change
        │
        ▼
  ┌─────────────┐  hit   ┌──────────────┐  clean  ┌─────────────┐
  │ Library     ├───────►│ Anti-cheat   ├────────►│ Adopt as    │
  │ match?      │        │ guard        │         │ Session     │
  └─────┬───────┘        └──────┬───────┘         └─────────────┘
        │ miss                  │ AC found → Session{Blocked}, UI explains
        ▼
  Heuristic: fullscreen/borderless covering monitor
             AND GPU 3D engine active > 30 s
             AND not on system denylist → ask user once, remember answer
```

- **Library scanners:**
  - Steam: `libraryfolders.vdf` + `appmanifest_*.acf`
  - Epic: `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item`
  - GOG: registry `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games`
  - Heroic/Lutris: JSON/YAML configs and SQLite

  These map exe path to `GameRef`, are rescanned on file-change notification, and cost nothing at idle.
- **Anti-cheat guard** (any hit means blocked):
  - Loaded modules of the game tree (enumerated via `EnumProcessModulesEx` with `PROCESS_QUERY_LIMITED_INFORMATION` where allowed, else from the image directory) matching known AC DLLs.
  - Loaded drivers (`EasyAntiCheat*.sys`, `BEDaisy.sys`, `vgk.sys`, `FACEIT.sys`, …).
  - Linux: Proton EAC/BattlEye runtime env vars and paths.
  - Signed `blocklist.toml` shipped with releases (minisign-verified).
- **System denylist:** compositor, audio, shells, launchers (`steam`, `steamwebhelper`, `EpicGamesLauncher`), browsers, our own binaries.

---

## 8. Overlay (`qs-overlay`)

- Separate process, spawned per open, gets its snapshot over IPC, then exits on close: **0 MB resident when hidden** (P-03). Optional "pre-warm" mode keeps it hidden and resident (≈ 30 MB) for ~60 ms faster open.
- `eframe` + `wgpu` (DX12 on Windows, Vulkan on Linux, GL fallback). Thumbnails are uploaded as textures once per open.
- Window:
  - Windows: borderless topmost `WS_EX_TOOLWINDOW`, on the game's monitor.
  - Linux: `wlr-layer-shell` (KDE/wlroots) via `smithay-client-toolkit`, else a normal fullscreen window; X11 override-redirect.
- Input: keyboard, mouse, `gilrs` gamepad (D-pad/stick navigation, A = switch, X = close, Y = pin, B = back).
- Exclusive-fullscreen games: the agent freezes the game *first* when `freeze_on_open` is set, so the overlay can take the display without fighting the game's swapchain.

---

## 9. Performance engineering

| Budget | How we hit it |
|---|---|
| Idle CPU < 0.05% | Everything event-driven (WinEvent hooks, inotify, pidfd, cgroup.events). The single 2 s policy tick runs only while sessions are suspended. `current_thread` runtime. |
| RSS < 12 MB | No UI toolkit in the agent (tray is native), `redb` mmap, postcard, no regex at runtime (patterns precompiled into `phf`/`aho-corasick` sets), `mimalloc` optional. |
| Freeze ≤ 30 ms | Handles opened at adopt time and cached. A single syscall per process (`NtSuspendProcess`) or per tree (`cgroup.freeze`). The thumbnail frame is grabbed in ≈ 5 ms; encoding happens after the freeze. |
| T2 resume ≤ 3 s / 6 GB | Parallel prefetch overlapping the outgoing game's freeze, kernel-driven async readahead (`PrefetchVirtualMemory` / `MADV_WILLNEED`), hottest-first ordering from the last `mem_stats` snapshot, zswap/zram recommended in `qs doctor`. |
| Zero frame impact | Agent threads at `THREAD_PRIORITY_BELOW_NORMAL` / `SCHED_IDLE` except the hotkey thread. No GPU usage by the agent. Eviction I/O tagged low priority (`IoPriorityLow`; `ioprio_set(IOPRIO_CLASS_IDLE)`). |

**Measurement:**
- `qs-testkit/fake-game` allocates N GB with a defined touch pattern, renders with wgpu, and timestamps each presented frame to a shared-memory ring. The harness measures hotkey→frozen, thaw→next-frame, and frame-time deltas of a foreground fake-game while another is evicted.
- `criterion` benches for journal append, IPC round-trip and transition().
- CI perf job on self-hosted Windows + Linux runners fails if any P-xx hard limit regresses by > 10%.

---

## 10. Testing strategy

| Layer | What | Tools |
|---|---|---|
| `qs-core` | Every transition; invariant "no reachable state leaves a Frozen process without a journal record" | `proptest` state-machine testing |
| Platform backends | Freeze/thaw/evict/prefetch on `fake-game` trees incl. fork storms during freeze | Integration tests, GitHub Actions `windows-latest` + `ubuntu-latest` (cgroup v2, systemd user session via `systemd-run --user`) |
| Crash safety | Kill the agent at every effect boundary (fault-injection points via the `failpoints` feature); assert zero frozen orphans after the supervisor runs | 1,000-iteration soak in nightly CI |
| IPC | Version negotiation, malformed frames (fuzzed) | `cargo-fuzz` |
| Detection | Store manifest parsing against fixture files | `insta` snapshots |
| Real games | Compat matrix of top-50 titles, manual + scripted (resume, input, audio) | Release checklist → `compat.toml` |
| Power-off | Hibernate/wake cycles with frozen sessions; wake-handling unit tests with mocked power events | Nightly on physical runners (VMs can't hibernate reliably) |
| `qs-vkstate` | **Round-trip conformance:** run a Vulkan workload N frames, save, restore into a fresh device, render frame N+1 on both, compare images pixel-exactly | Vulkan CTS-derived samples, vkcube, Sascha Willems samples, `fake-game` |
| Capsule | Save/restore at random points (incl. mid-frame, during loading screens) × 500; restore after reboot | Nightly, AMD + Intel + NVIDIA runners |
| Save format | Fuzz `.qsg` and manifest parsing; corrupt-chunk detection | `cargo-fuzz` |

---

## 11. Security & privacy

- Least privilege: the user-level agent; the elevated broker is opt-in with a narrow API (§6.3).
- No process memory reads or writes, no injection, no hooks into game processes.
- IPC is local only and ACL'd to the user (§6.1).
- Blocklist and update manifests are minisign-signed. Updates are user-confirmed.
- No telemetry. Optional local stats only. Logs are stored locally with rotation (≤ 10 MB) and contain no window titles unless `log_titles = true`.

---

## 12. Packaging & distribution

| Platform | Artifact | Autostart |
|---|---|---|
| Windows | MSI (WiX via `cargo-wix`), winget manifest, portable zip | `HKCU\...\Run` → `qs-agent --supervise`; broker as optional service |
| Linux | `.deb`, `.rpm`, AUR, Flatpak* | `systemd --user` unit `qs-agent.service` |

v2 capsule packages add `qs-criu-helper` (systemd system unit + D-Bus policy + polkit action), CRIU and the capsule runtime image. They ship as a separate `quickswitch-capsule` package so v1 users don't need root components.

\*The Flatpak sandbox blocks cgroup writes and cross-process `process_madvise`. The Flatpak ships the UI only and talks to a host-installed agent, or the agent runs via `flatpak-spawn --host`. Native packages are recommended.

---

## 13. Risks & mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Anti-cheat flags suspension as tampering | User bans | Default block on AC detection, no injection, minimal handle rights, signed blocklist, clear UI |
| Game breaks on resume (timers, audio, device-lost) | Bad UX | Compat DB with per-title quirks (e.g. "force T1 only", "re-focus twice"), one-click "close & relaunch" |
| VRAM exhaustion with several frozen games | New game stutters / fails | VRAM accounting + budget rule 3, slot limit, prompt to close oldest |
| Windows commit limit (paging doesn't free commit) | OOM in foreground game | Rule 4: commit ceiling check, `qs doctor` suggests larger pagefile |
| No swap on Linux | T2 is ineffective | `qs doctor` detects it and suggests zram/zswap; T2 is hidden in the UI if swap = 0 |
| Wayland focus/overlay limits | Degraded switcher | Portals + layer-shell where available, graceful fallback, documented per DE |
| Agent crash leaves games frozen | Critical | Journal-before-syscall, supervisor/`ExecStopPost` panic, cgroup-based recovery, soak tests |
| `NtSuspendProcess` is undocumented | API risk | Stable for 20+ years, used by Process Explorer/Resource Monitor; `SuspendThread` fallback behind a feature flag |
| Hibernate unavailable (lockdown, no swap, disabled hiberfile) | PO unusable | Capability check + guidance in `qs doctor`; feature greyed out, never fails silently |
| Venus overhead too high for demanding titles | Capsule unattractive | C0 go/no-go gate on measured overhead; opt-in per game; T1/T2 always available |
| Incomplete Vulkan state capture (extensions, edge cases) | Corrupted or black frames after restore | Allowlist of supported extensions, reported at launch (F-38); pixel-exact round-trip tests; refuse capsule for unknown extensions |
| NVIDIA driver lacks a required feature or behaves differently | No capsule on NVIDIA | Validate in C0; NVIDIA falls back to T1/T2 + PO |
| CRIU can't dump something in the capsule (PipeWire, Wine quirks) | Save fails | Capsule invariant enforced at launch (scan fds); `qs-pulse` fallback; save is atomic, so failure never loses the running game |
| Upstream churn (Mesa Venus protocol, virglrenderer) | Breaks restore | Pin versions per capsule runtime; manifest records them; restore refuses on mismatch |
| Root helper attack surface | Privilege escalation | Two-method API, fixed CRIU args, uid + path checks by fd, polkit, fuzzed D-Bus input |

---

## 14. T3 capsule saves (Linux, v2)

### 14.1 Idea

A normal game process can't be checkpointed because it holds three kinds of state nobody can serialize from outside:
- **GPU driver state** inside its address space and fds on `/dev/dri`
- **live connections** to the display server, audio server and input devices
- **kernel objects** that CRIU can't recreate

The Xbox avoids this by giving each game a paravirtualized GPU and virtual devices. The capsule does the same in user space, without a VM.

> **Capsule invariant:** no process inside the capsule holds a GPU fd, a connection to a system service, or a device node. Everything it talks to is either *inside* the capsule (and therefore dumped by CRIU) or reachable through `qs-capsuled`, a single checkpoint-aware broker that owns all outward connections.

With that invariant, saving = **CRIU dump of the capsule** + **GPU state from the renderer**, and both can be restored on a fresh boot.

### 14.2 Process topology

```
┌───────────────────────── capsule (user+pid+mnt+net+ipc+uts ns, cgroup qs-cap-<id>.scope) ──────────┐
│                                                                                                     │
│  game.exe ── Wine/Proton ── DXVK / VKD3D-Proton ──┐            wineserver (per-prefix, inside)      │
│  (or native Linux game) ──────────────────────────┤                                                 │
│                                                   ▼                                                 │
│                       qs-wsi layer (Vulkan layer: own VkSurface/VkSwapchain, no GPU)                │
│                                                   ▼                                                 │
│                       Mesa Venus ICD (vtest transport) ── cmd ring in memfd ─┐                      │
│                                                                              │                      │
│  qs-cwm (headless Wayland compositor, software) ◄── Xwayland (rootless, -shm) │                      │
│  pipewire + pipewire-pulse (no devices, one bridge sink)                     │                      │
│  /dev/input/event* nodes of virtual pads (bind-mounted, hot-pluggable)       │                      │
│                                                                              │                      │
│  qs-capsuled  ◄── the ONLY process with outward sockets ─────────────────────┤                      │
└──────────────────────────────────────────────────────────────────────────────┼──────────────────────┘
          unix sockets (renderer, presenter, audio, input, control)            │ memfd (ring + host-visible mem)
┌──────────────────────────────────────────────────────────────────────────────▼──────────────────────┐
│ qs-renderer (outside, user)                                                                         │
│   Venus render server (vkr decoder) → qs-vkstate layer (object graph, handle wrap) → real Vulkan ICD│
│   presenter: real Wayland/X11 window, blits swapchain images, receives input                        │
│   audio out: PipeWire stream to the real server                                                     │
└─────────────────────────────────────────────────────────────────────────────────────────────────────┘
┌──────────────────────┐   D-Bus (polkit)   ┌───────────────────────────────┐
│ qs-agent (capsule    │ ─────────────────► │ qs-criu-helper (system, root) │ → criu dump / restore
│ manager in v2)       │                    └───────────────────────────────┘
└──────────────────────┘
```

### 14.3 Isolation

| Aspect | Setup |
|---|---|
| Namespaces | Unprivileged user namespace + pid, mount, net, ipc, uts, cgroup. The pid namespace means restored PIDs never collide with host PIDs. |
| cgroup | `qs-cap-<id>.scope` under the user's `app.slice`, created via systemd (same path as §4.2). It is used for freeze and memory accounting. |
| Filesystem | Minimal rootfs (Steam Linux Runtime "sniper" image, or host `/usr` read-only). Game install dir mounted **read-only**. Wine prefix / save dirs writable. `/tmp`, `/run/user` private. |
| Devices | **No** `/dev/dri`, `/dev/snd` or `/dev/hidraw*`. `/dev/input/event*` only for the capsule's own virtual pads. |
| Network | Own net namespace with `pasta` (user-mode NAT, used by Podman). CRIU runs with `--tcp-close`, so restore drops all connections (F-36). |
| Environment | `VK_ICD_FILENAMES` → Venus only, `VK_INSTANCE_LAYERS` = qs-wsi, `SDL_JOYSTICK_DISABLE_UDEV=1` (SDL watches `/dev/input` via inotify, so hot-plug works without udev), `PULSE_SERVER` → capsule pipewire-pulse, `WAYLAND_DISPLAY`/`DISPLAY` → qs-cwm/Xwayland. |

Capsule creation is unprivileged. Only checkpoint and restore need privileges (§14.8).

### 14.4 GPU: API remoting + state tracking

**Transport.** Mesa's **Venus** driver encodes Vulkan calls into a shared-memory command ring. Venus is the same driver used for virtio-gpu in VMs, here using its *vtest* socket transport, so no VM is needed. The decoder side (virglrenderer's `vkr`) runs in `qs-renderer` and makes the real calls. Venus already batches and executes asynchronously, which is why the overhead target is achievable (P-20).

**Memory.**
- **Host-visible memory:** `qs-renderer` allocates it from a **memfd** shared with the capsule and imports it with `VK_EXT_external_memory_host`. The game's mapped pointers point into plain shared memory, which CRIU dumps like any other page.
- **Device-local memory:** lives only in the renderer and is read back at save time.

**`qs-vkstate` (Rust Vulkan layer, loaded only in qs-renderer, never in the game).**
- Wraps every dispatchable and non-dispatchable handle in a stable *virtual handle*. The vkr object-id table therefore stores values that stay valid across restore.
- Records the object graph: create-infos, memory bindings, image layouts, descriptor writes, pipeline SPIR-V, the contents of command buffers in executable state (games reuse pre-recorded command buffers), and sync object state (fence signaled bit, timeline semaphore values, binary semaphore pending state resolved by idle).
- Device creation always enables `bufferDeviceAddressCaptureReplay` (and `descriptorBufferCaptureReplay` when used) and records opaque capture addresses. On replay, buffers land at **the same GPU addresses**, so device pointers the game stored in its own memory stay valid.
- Pipelines are re-created from recorded SPIR-V plus a persisted `VkPipelineCache`, which makes restore fast on the same driver.

**Required real-driver features** (checked at `qs capsule run`, otherwise F-38 fallback):
- `VK_EXT_external_memory_host`
- `bufferDeviceAddressCaptureReplay`
- Venus-supported core 1.3

Mesa RADV/ANV meet these today. NVIDIA proprietary must be validated in C0.

**Renderer base, decided in C0:**

| Option | For | Against |
|---|---|---|
| **virglrenderer `vkr` + Mesa Venus** (default) | Upstream, actively maintained, Vulkan 1.3+, vtest transport already exists | No snapshot support, so we add it via qs-vkstate |
| gfxstream (Android Emulator) | Has partial GPU snapshot support already | Tied to emulator build system; guest driver less common on desktop Linux |

### 14.5 Display and input

- **qs-cwm:** a headless, software-only Wayland compositor built on `smithay`, with no GPU. Proton/Wine X11 games use a rootless **Xwayland** started with `-shm` (no glamor). Both are ordinary processes that CRIU dumps.
- **qs-wsi** implements `VK_KHR_surface`/`VK_KHR_swapchain` for Wayland, Xlib and XCB surfaces itself:
  - Swapchain images are ordinary Venus images.
  - `vkQueuePresentKHR` sends `{image_id, damage, present_mode}` to the presenter through `qs-capsuled`.
  - The presenter lives in the **same `VkDevice`** inside qs-renderer, so presentation is one GPU blit (≈ 0.2 ms at 4K) and no pixels cross process boundaries.
  - The game's X/Wayland windows exist only for input, focus and sizing.
- **Outer window:** a real toplevel on the user's compositor, owned by qs-renderer. Its size and fullscreen state drive qs-cwm's output mode. Keyboard and mouse input is forwarded as `wl_seat` events.
- **Gamepads:** `qs-capsuled` creates one `uinput` device per real pad and bind-mounts only that node into the capsule. Before a save the pads are **unplugged** and after restore they are re-created. Games treat this as a normal controller hot-plug (F-37).

### 14.6 Audio

The capsule runs `pipewire` + `pipewire-pulse` with **no device access** and a single sink whose PCM goes over a socket (through qs-capsuled) to qs-renderer, which plays it as a normal stream on the real PipeWire server. On save the stream is corked. On restore the outer stream is recreated and the inner graph never notices.

Fallback, if PipeWire's memfd/eventfd use turns out not to be dumpable in C0: a minimal PulseAudio-protocol server in Rust (`qs-pulse`), enough for SDL, OpenAL, FAudio and winepulse.

### 14.7 Save / restore

**Save** (`qs capsule save`, or automatic on suspend):
```
 1. agent  : Journal(CapsuleSaveIntent{id, slot})
 2. capsuled: unplug pads, cork audio
 3. agent  : cgroup.freeze = 1 on qs-cap-<id>.scope            (no new commands can be enqueued)
 4. renderer: drain Venus ring up to committed tail; vkDeviceWaitIdle
 5. vkstate: serialize object graph + stream device-local memory (staging buffers, 256 MB chunks)
             → zstd → gpu.qsg.zst                               (overlaps with step 6)
 6. helper : criu dump --tree <capsule pid1> --freeze-cgroup <scope> --tcp-close
                  --ext-unix-sk --leave-running(if keep-running)
             → criu-image-streamer → zstd → criu.img.zst
 7. agent  : write manifest.toml + thumb.webp; fsync; rename slot.tmp → slot  (atomic)
 8. if keep-running: cgroup.freeze = 0, re-plug pads, uncork  else: kill capsule
```

**Restore** (`qs capsule restore`):
```
 1. validate manifest: GPU PCI id + model, driver + Mesa/Venus version, kernel major,
    Proton/runtime build, game build id, hashes (exe + DLLs; size+mtime for the rest)   (F-34)
 2. start fresh qs-renderer; vkstate replays in dependency order:
    instance → device (capture-replay on) → memory (same host-pointer memfds) → buffers/images (same
    addresses) → bind → upload contents → views/samplers → pipeline layouts → pipelines (cache) →
    descriptor pools/sets → command buffers (re-recorded) → sync objects (signaled/timeline values)
 3. agent creates new outward sockets; helper runs
    criu restore --inherit-fd <new sockets → capsuled's external fds> into a new frozen scope
 4. capsuled post-restore hook: re-handshake renderer (ring head/tail from saved state),
    presenter, audio; re-plug pads
 5. cgroup.freeze = 0 → first present → Journal(CapsuleRestored)
```

**Slot layout:** `$XDG_DATA_HOME/quickswitch/saves/<game>/<slot>/`
```
manifest.toml   # versions, hashes, sizes, timestamps, quickswitch format version
criu.img.zst    # process images (streamed)
gpu.qsg.zst     # object graph + resource contents, chunked, per-chunk CRC
thumb.webp
```

**Failure handling:**
- Save failure at any step: discard the `slot.tmp` directory and thaw the capsule. The game is never lost.
- Restore failure: kill the partial capsule and renderer, keep the slot, offer to "start the game normally".
- Replay watchdog: 30 s with no progress triggers a restore failure.

### 14.8 Privileges

CRIU needs `CAP_CHECKPOINT_RESTORE` and `CAP_SYS_PTRACE`, plus namespace-related capabilities for restore. **`qs-criu-helper`** is a small root system service (systemd, D-Bus activated) with a polkit-gated API of exactly two methods:
- `Dump(capsule_id, out_dir)`
- `Restore(slot_dir, inherit_fds)`

It accepts only capsules whose cgroup belongs to the caller's uid, and only directories under the caller's save root (opened with `O_NOFOLLOW`, checked by fd). It runs CRIU with a fixed argument list, so no caller-supplied flags are accepted. Everything else runs as the user.

### 14.9 Windows: considered and rejected for now

| Approach | Verdict |
|---|---|
| Per-process checkpoint driver (save threads, handles, ALPC ports, win32k window state, csrss state) | Undocumented, changes every Windows build, would need a signed kernel driver, and anti-cheat would treat it as hostile. **Rejected.** |
| Capsule-equivalent using a Linux VM on a Windows host (Venus in the guest) | WHPX/QEMU and Hyper-V offer no Venus/virtio-gpu path with snapshot. **Revisit** if that changes. |
| Hyper-V GPU-P VM | Checkpoints are not supported with GPU partitioning. **Rejected.** |

Windows therefore ships T1 + T2 + PO. We revisit if Windows ships a supported process-checkpoint mechanism.

### 14.10 Capsule performance

| Overhead source | Mitigation |
|---|---|
| Command encode/decode over the ring | Venus async batching, large ring (16 MB), renderer decode thread pinned to a P-core |
| Present blit | One same-device copy; mailbox/FIFO semantics preserved by the presenter |
| Host-visible memory via host pointers | Imported, so no copies; memory type chosen to match the original request |
| Save time | GPU readback overlaps CRIU dump and zstd (multi-threaded), all streamed directly to disk |
| Restore time | Pipeline cache, parallel resource uploads, CRIU lazy-pages (`--lazy-pages`) to fault in RAM after first frame (stretch goal) |

---

## 15. Open questions

1. Should `freeze_on_open` default to true (Xbox-like) or false (non-disruptive peek)?
2. Ship the Windows broker in v1 or defer elevated-game support?
3. UI toolkit: `egui` (chosen for speed/footprint) vs `Slint` (nicer theming, declarative), to be revisited after the M3 spike.
4. Gamescope / Steam Deck: integrate as a gamescope plugin or a Decky loader extension? (The capsule's qs-cwm could also *be* the gamescope replacement on Deck.)
5. Capsule renderer base: virglrenderer `vkr` (default) vs gfxstream, to be decided by the C0 spike.
6. Should capsule saves be portable across driver *minor* versions if pipeline caches are dropped and only SPIR-V replays? This needs C1 data.
7. Capsule rootfs: reuse the Steam Linux Runtime (best Proton compatibility) or ship our own minimal image?
