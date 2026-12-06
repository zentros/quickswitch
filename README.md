# QuickSwitch

Xbox-style **Quick Resume for PC games** on Windows and Linux, written in Rust.

Press **Alt+F5** in a game and it freezes in place: no CPU, no GPU work, its memory moves to
disk, and it disappears from the taskbar. Start it again (from Steam, a desktop shortcut or the
QuickSwitch window) and it continues from the same frame, with no loading screen.

> **Status: M1 on Windows.** Tray app with a freeze hotkey, a small window listing frozen games,
> settings, relaunch-to-resume through Steam or desktop shortcuts, and a crash-safe journal. On
> Linux, the `qs` command-line tool works (freeze / evict / thaw); the app comes later. See the
> [roadmap](docs/SPEC.md#11-roadmap).

## Install (Windows)

Needs [Rust](https://rustup.rs). From the repository folder:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

This builds QuickSwitch, installs it to `%LOCALAPPDATA%\Programs\QuickSwitch` (no admin needed),
adds a Start menu entry and starts it in the tray. It starts with Windows; you can turn that off in
Settings.

## Use it

| To… | Do this |
|---|---|
| Freeze the game you're playing | Press **Alt+F5** |
| See frozen games, resume or quit one | Click the tray icon (or press Alt+F5 on the desktop) |
| Resume a game | Start it again from Steam or its QuickSwitch desktop shortcut, or click **Resume** |
| Change the shortcut, or keep memory in RAM | Open the window → **Settings** |

### Make relaunching resume the game

- **Steam:** in QuickSwitch → Settings, click **Copy** next to the launch option and paste it into
  the game's Steam **Properties → Launch Options**. It looks like
  `"C:\Users\you\AppData\Local\Programs\QuickSwitch\qs-launch.exe" %command%`. Pressing Play then
  resumes the frozen game instead of starting a new copy.
- **Other games:** freeze the game once, then click **Desktop shortcut** in QuickSwitch.
  Double-clicking that shortcut starts the game, or resumes it if it's frozen.

### Good to know

- **Steam may still show the game as Running** while it's frozen, for games that use Steam's API
  (most do): the game registers itself with Steam directly. Games started through `qs-launch` are
  shown as stopped where Steam relies on the process it launched. **Don't press Steam's STOP** on
  a frozen game, because that ends it; resume it from QuickSwitch instead.
- **Don't freeze online games or games with anti-cheat** (Valorant, Fortnite, Apex, CoD, anything
  with EasyAntiCheat / BattlEye). Online games will disconnect, and anti-cheat might treat it as
  tampering. Anti-cheat detection arrives in M2.
- Use **borderless or windowed** mode. Exclusive fullscreen works but may flicker on resume.
- Frozen games don't survive a reboot (power-off resume via hibernate is next; see the
  [spec](docs/SPEC.md)).
- If anything ever looks stuck: tray icon → **Resume all games**, or run `qs panic`.

## Docs

- [Spec sheet](docs/SPEC.md): what QuickSwitch does, performance budget, safety rules, roadmap
- [Architecture](docs/ARCHITECTURE.md): how it's built, including the v2 Linux *capsule* for
  full-state, reboot-proof saves

## How it saves state

| Tier | What happens | Survives reboot | Status |
|---|---|---|---|
| **T1 Freeze** | Every thread of the game's process tree is suspended; RAM/VRAM stay resident | No | ✓ |
| **T2 Freeze + Evict** | T1, then RAM is pushed to the pagefile/swap and prefetched back on resume (default) | No | ✓ |
| **PO Power-off** | Freeze everything, then hibernate the PC | Survives power-off | next |
| **T3 Capsule** | Game runs with forwarded GPU calls; process + GPU state saved to a file | Yes | v2, Linux |

Measured on Windows 11: freezing a test game takes 12–14 ms, moving 313 MiB to disk about 80 ms,
and resuming about 20 ms.

## Workspace

```
crates/qs-core              domain types, process-tree logic, deny list (pure, no I/O)
crates/qs-platform          ProcessBackend trait
crates/qs-platform-windows  NtSuspendProcess, working-set trim, prefetch, windows, Job Objects
crates/qs-platform-linux    systemd scopes, cgroup.freeze, memory.reclaim, process_madvise
crates/qs-store             freeze journal, settings, session list
crates/qs-ipc               named-pipe protocol between the app and qs-launch
crates/qs-testkit           fake-game / fake-window-game and end-to-end tests
bins/quickswitch            QuickSwitch.exe: tray, hotkey, window (Windows)
bins/qs-launch              launcher stub for Steam and desktop shortcuts (Windows)
bins/qs                     command-line tool (Windows and Linux)
scripts/                    install.ps1, e2e-windows.ps1
```

```powershell
cargo test --workspace                                 # unit + process-level tests
powershell -File scripts\e2e-windows.ps1               # full app flow with a simulated Alt+F5
```

The command-line tool is still there for scripting and Linux:
`qs freeze <game> [--evict]`, `qs thaw <game>`, `qs status`, `qs panic`.
