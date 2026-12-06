# QuickSwitch

Xbox-style **Quick Resume for PC games** on Windows and Linux, written in Rust.

Press a hotkey, pick another game, and the one you were playing freezes in place: no CPU, no GPU
work, and its RAM moves to disk. Switch back and it continues from the same frame, with no
loading screen.

> **Status: M0 (spike).** The `qs` command-line tool can freeze, evict and thaw a game's whole
> process tree on Windows and Linux, with a crash-safe journal. The background agent, hotkeys,
> switcher overlay and power-off resume come next. See the [roadmap](docs/SPEC.md#11-roadmap).

## Docs

- [Spec sheet](docs/SPEC.md): what QuickSwitch does, performance budget, safety rules, roadmap
- [Architecture](docs/ARCHITECTURE.md): how it's built, including the v2 Linux *capsule* for
  full-state, reboot-proof saves

## How it saves state

| Tier | What happens | Survives reboot | Status |
|---|---|---|---|
| **T1 Freeze** | Every thread of the game's process tree is suspended; RAM/VRAM stay resident | No | **M0 ✓** |
| **T2 Freeze + Evict** | T1, then RAM is pushed to the pagefile/swap and prefetched back on resume | No | **M0 ✓** |
| **PO Power-off** | Freeze everything, then hibernate the PC | Survives power-off | v1 |
| **T3 Capsule** | Game runs with forwarded GPU calls; process + GPU state saved to a file | Yes | v2, Linux |

## Try it (M0)

```sh
cargo build --release
./target/release/qs tree  <game.exe | pid>   # show the process tree and memory held
./target/release/qs freeze <game> --evict    # freeze (T1) and push memory to disk (T2)
./target/release/qs status                   # what QuickSwitch has frozen
./target/release/qs thaw  <game>             # prefetch memory, then resume
./target/release/qs panic                    # thaw everything QuickSwitch ever froze
```

`fake-game` (from `qs-testkit`) is a safe target to experiment with:

```sh
./target/release/fake-game --mb 512 --children 1 --tick-file tick.txt
```

Measured on Windows 11 with `fake-game --mb 512`: freezing took 14 ms, evicting 537 MiB took
83 ms, and thawing took 19 ms.

### Platform notes

- **Windows:** no admin needed for games running as your user. Games running as administrator
  need an elevated terminal for now.
- **Linux:** needs cgroup v2 and a systemd user session (any modern desktop). The game is moved
  into its own `qs-*.scope` and frozen with the cgroup freezer. `evict` needs kernel 5.19+ and
  swap or zram.
- Anti-cheat titles are **not** detected yet (that arrives in M2). Don't freeze online games
  with kernel anti-cheat.

## Workspace

```
crates/qs-core              domain types, process-tree logic, deny list (pure, no I/O)
crates/qs-platform          ProcessBackend trait
crates/qs-platform-windows  NtSuspendProcess, working-set trim, PrefetchVirtualMemory
crates/qs-platform-linux    systemd scopes, cgroup.freeze, memory.reclaim, process_madvise
crates/qs-store             crash-safety freeze journal
crates/qs-testkit           fake-game + end-to-end tests
bins/qs                     CLI
```

```sh
cargo test --workspace   # on Linux, run inside your desktop session
```
