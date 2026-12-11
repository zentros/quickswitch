# Suspend and resume on Linux: reliability notes

This covers the work on the `linux-reliability` branch, which both editions share: QS Launcher
(`main` line) and the background service (`functionality-only`). It says what was wrong, why,
what changed, how it was measured, and what is still unverified.

## 1. What went wrong, and why

Every cause below was found in the source and backed by the logs on the test machine
(`~/.local/state/qs-launcher/session.log*`, `~/.local/state/quickswitch/activity.log`). The
machine: RTX 3050 4 GB, 16 GB RAM, a 24 GiB swap file, kernel 7.3 (CachyOS), gamescope 3.17.

| # | Symptom | Root cause |
|---|---|---|
| 1 | Pressing Guide sometimes did nothing, then acted much later, or twice | The input thread time-stamped a press when it *forwarded* it, not when it arrived. Presses that queued up behind a slow frame looked fresh and passed the 600 ms "stale" filter, so they replayed later. |
| 2 | Same | The input thread made an X11 `foreground()` round trip for every press, so presses waited on the X server. |
| 3 | Taps lost while a stick moved | gilrs state was published only after 8 ms with no events. A moving stick never goes quiet, so a quick tap could start and end unseen. |
| 4 | Freezing took 460 to 770 ms; a mute once took 531 ms | Slow work ran under the engine's global lock: the `gamescopectl screenshot` subprocess (most of that time), `pw-dump`/`wpctl`, and eviction. The kernel freeze itself took 1 to 5 ms. Meanwhile every other request waited on the lock. |
| 5 | "Guide: still busy with the last press" | Presses that came while busy, or within 600 ms of a screen change, were dropped without any feedback. |
| 6 | Resuming took 5 to 6 s (6042 ms and 4867 ms in the logs) | Every game was pushed to swap as soon as it was frozen (`evict_on_freeze` on by default): 2.4 GiB in 12.5 s, 2.2 GiB in 8.8 s. A resume then had to page all of it back in, and fought the eviction that was still running. |
| 7 | "Evicted" games that weren't | A partial eviction was recorded as a full one. |
| 8 | Some processes of a game kept running while it was "frozen" | Processes were listed from the game's top cgroup only (not its children), and adoption raced with games that fork while being moved. RDR2's cgroup held 1 process. |
| 9 | Grouping games under one scope sometimes failed | systemd's "unit exists" error says "was already loaded or has a fragment file", which the code didn't recognise. Also `AttachProcessesToUnit` is refused for non-delegated scopes. |
| 10 | A game could be left frozen with nothing recording it | On startup, `reconcile` cleared journal entries without checking that the thaw had worked. |

`panel_to_home` thawing games on Linux was already fixed in the uncommitted work found in the
repository (committed as found in `96aca00`).

## 2. What changed

### One state machine per session (`qs-core/src/state.rs`)

```
          suspend                     ok
Running ───────────► Suspending ───────────► Suspended
   ▲                    │ fail, rolled back     │ resume
   │◄───────────────────┘                       ▼
   │                   ok                    Resuming
   └─────────────────────────────────────────── │
                         fail, still frozen     ▼
                                          RecoveryRequired ──resume──► Resuming
Any state ──exit──► Exited
```

- **The kernel decides.** `cgroup.events` (`frozen 0/1`) is read on every refresh. If it
  disagrees with the recorded state outside a transition (someone ran `qs recover`, or froze it
  by hand), the record follows the kernel (`Machine::observe`).
- **A request gets a ticket.** A request is accepted only from a state where it makes sense.
  `Suspend` on a suspended game answers "already" and does nothing, so requests are idempotent.
  A request during a transition is answered "busy" and dropped, never queued. A worker's result
  carries its ticket (a generation number), so a result that arrives after the game exited or
  was recovered is ignored.
- **Failures are explicit.** A failed freeze is rolled back (thawed) and *verified* thawed. If
  the rollback can't be verified, the state becomes `RecoveryRequired` and the journal is kept.
  The only way out is a resume, which `qs recover` also does.

### Nothing slow under a lock

- **Launcher (`qs-engine`):** the lock covers bookkeeping only. The screenshot runs after the
  freeze and off the lock, and only on Linux. Muting goes through an ordered queue thread
  (`audio_queue.rs`). Eviction runs on its own thread in 128 MiB steps; it checks a cancel flag
  every step and has a 20 s budget. A resume cancels it.
- **Service (`qs-service`):** requests are accepted under the lock in microseconds and carried out
  on a worker thread. File reads of other processes (`/proc`, `cgroup.procs`) happen before the
  lock is taken.

### Input that can't replay

- `pad.rs` stamps each press with the moment it was seen, and the UI drops presses older than
  400 ms (`GUIDE_STALE`).
- The window in front is tracked by its own thread every 120 ms. The input path reads a cached
  value and never waits on X11.
- gilrs state is published after every event batch, and taps between polls are latched, so a
  moving stick no longer hides a tap.
- In the service, the controller shortcut is a held chord (`qs-core/src/chord.rs`). It fires once
  per hold and re-arms only after a button is released. The polling loop never waits for the
  action, which runs on its own thread.

### cgroups

- **Membership is recursive.** `cgroup_procs` walks child cgroups, so a game's helper processes
  are listed even when they live in children. Zombies (state Z) are not in `cgroup.procs` and are
  ignored.
- **Adoption is complete.** After the root process moves, up to 4 more passes move anything forked
  meanwhile. Better still, the launch wrapper (`qs-wrap`, service edition) makes this unnecessary:
  the game is born inside its scope.
- **Grouping works without delegation.** A process joins an existing scope by being written into
  the scope's `cgroup.procs`. The `user@UID.service` tree belongs to the user, so no root is
  needed. `AttachProcessesToUnit` is kept as a fallback.
- **Freezes are verified.** `cgroup.events` must say `frozen 1`; a thaw must read back `frozen 0`.
- **The journal is honest.** A journal entry is cleared only after its thaw is verified.
  `reconcile` thaws QuickSwitch scopes that are frozen but have no owner.
- **PID reuse.** Sessions are identified by their cgroup (or by pid plus start time), never by a
  bare pid.

### Memory: off the default path

Moving a whole game to swap as soon as it freezes was the main cause of slow resumes, so it is
no longer the default.

| `memory_mode` | What happens |
|---|---|
| `disabled` | Freeze and thaw only. A frozen game stays in RAM, and the kernel swaps it if it must. |
| `balanced` (default) | Nothing at freeze time. When RAM use reaches 85%, the longest-suspended game goes to swap through `memory.reclaim`, in steps that can be cancelled. Resuming cancels it at once. |
| `aggressive` | Evicts at freeze time, and also uses per-process `process_madvise(MADV_PAGEOUT)` (which needs `CAP_SYS_NICE` for processes you don't own). |

- On resume, only pages that are really in swap are prefetched (`Swapped:` in smaps), capped at
  2 GiB and 3 s, in the background. Mappings are not all prefetched blindly.
- Reports are honest: `process_madvise` reports the bytes it processed, not the bytes it moved,
  so moved memory is measured from RSS before and after. A game counts as "evicted" only when at
  most a quarter of it is left in RAM and the work wasn't cancelled. An `EPERM` without
  `CAP_SYS_NICE` is reported as such.

### Video memory (`qs-platform-linux/src/gpu.rs`)

- **Measuring.** Used and total VRAM come from NVML on NVIDIA. NVML is loaded at run time, so the
  program doesn't need it to start. On AMD and Intel they come from sysfs `mem_info_vram_*`. Each
  game's own share is read per process from NVML, or from DRM `fdinfo` deduplicated by
  `drm-client-id`.
- **Before a launch.** `vram_guard = "warn"` (the default) warns when free VRAM is under
  `vram_reserve_mib` (768 MiB) while suspended games hold some, and offers to close one.
  `single_session` allows one game at a time and offers to close the other. `off` does nothing.
- **Never silent.** Nothing is ever closed without being asked. There is no GPU reset or driver
  trickery.

A frozen game keeps its VRAM. That is the core limit on a 4 GB card, and the
[research notes](FUNCTIONALITY-ONLY.md#research-findings) cover why.

## 3. Measured results

All results come from the test machine on 2026-12-11. Synthetic "games" are real processes in
real scopes, run against the real kernel; no real game was used in these runs.

| Test | Result |
|---|---|
| `cargo test --workspace` | all pass |
| `qs-testkit linux_sessions`, run 40 times | 40/40 pass |
| 50 freeze/thaw cycles (kernel time, verified) | worst freeze 96 µs, worst thaw 47 µs |
| Adoption while the game forks during the move | every live child caught (zombies excluded by design) |
| Wrapper scope from the start | all processes inside from the first sample |
| Cancelling an eviction | returns in under 200 ms |
| Eviction of a process you don't own, without `CAP_SYS_NICE` | moved 0 bytes, reported as "needs CAP_SYS_NICE" |
| Engine, from acceptance to a verified freeze (launcher path, no screenshot) | 15 to 18 ms |
| Engine, from resume to a verified thaw (no eviction) | under 1 ms |
| Engine restart with a game frozen | still Suspended; orphan scopes thawed |
| Service: suspend request accepted over the socket | 0.15 to 0.29 ms |
| Service: suspend, accepted to kernel-verified | 0.6 to 2.9 ms |
| Service: resume, accepted to kernel-verified | 0.7 to 3.0 ms |
| Service: 10 rapid toggles, then 8 simultaneous toggles from 8 clients (16 runs) | no replays: the state never changed after the presses stopped; 6 or 7 of 8 simultaneous presses were dropped as busy |
| Service restart with SIGUSR1 | game stays frozen; same id and title afterwards |
| Service stop with SIGTERM | every game thawed, verified |
| `qs recover` with an empty journal | thawed a hand-frozen scope |
| NVML per-process VRAM against `nvidia-smi` | 38.9 MB vs 38 MiB for the same process |

## 4. Not verified yet

- **Real games, end to end.** No real game was run on either edition after these changes. That
  includes resume latency with a multi-GB game and audio coming back, DXVK/VKD3D titles, and
  anti-cheat titles.
- **The new input path in the launcher with a physical controller.** It was checked through tests
  and code paths only.
- **What gamescope shows for a frozen game.** The screenshot runs after the freeze, so it should be
  the last frame. Not confirmed on screen.
- **A full sleep and wake cycle** with a game suspended.

## 5. Emergency recovery

If a game is stuck frozen:

```sh
qs recover                 # thaws every frozen QuickSwitch scope and unmutes, verified
```

By hand, without QuickSwitch:

```sh
for f in /sys/fs/cgroup/user.slice/user-$(id -u).slice/user@$(id -u).service/app.slice/qs-*.scope/cgroup.freeze; do
  echo 0 > "$f"
done
grep frozen /sys/fs/cgroup/user.slice/user-$(id -u).slice/user@$(id -u).service/app.slice/qs-*.scope/cgroup.events
```

Every `frozen` should read `0`. Neither command needs root.
