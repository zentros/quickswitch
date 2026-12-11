//! `qs`: QuickSwitch command-line tool.
//!
//! M0 talks to the OS directly. From M1 on, the same commands go through the qs-agent over IPC.

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use qs_platform::{FreezeJournal, Group, ProcInfo, ProcessBackend, human_bytes};
use qs_store::Journal;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(name = "qs", version, about = "QuickSwitch: Quick Resume for PC games")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List processes, optionally filtered by name.
    Ps { filter: Option<String> },
    /// Show a game's process tree and the memory it holds.
    Tree { target: String },
    /// Freeze a game's whole process tree: no CPU, no GPU work, state kept in memory (T1).
    Freeze {
        /// PID or executable name.
        target: String,
        /// Also push its memory out to the pagefile/swap afterwards (T2).
        #[arg(long)]
        evict: bool,
        /// Freeze again even if QuickSwitch already froze it.
        #[arg(long)]
        force: bool,
    },
    /// Resume a frozen game.
    Thaw {
        target: String,
        /// Skip reading evicted memory back in before resuming.
        #[arg(long)]
        no_prefetch: bool,
    },
    /// Push a frozen game's memory out to the pagefile/swap (T1 → T2).
    Evict { target: String },
    /// Show memory held by a game's process tree.
    Stats { target: String },
    /// List everything QuickSwitch currently has frozen.
    Status,
    /// Thaw everything QuickSwitch ever froze and didn't thaw (journal, and on Linux every
    /// frozen QuickSwitch scope). Safe to run any time, from any terminal or over SSH.
    #[command(alias = "recover")]
    Panic,
}

fn backend() -> Box<dyn ProcessBackend> {
    #[cfg(windows)]
    return Box::new(qs_platform_windows::WindowsBackend::new());
    #[cfg(target_os = "linux")]
    return Box::new(qs_platform_linux::LinuxBackend::new());
    #[cfg(not(any(windows, target_os = "linux")))]
    compile_error!("QuickSwitch supports Windows and Linux");
}

/// Resolves a PID or a name to one root process. With several same-named processes (e.g. a
/// game that spawns helpers named like itself), picks the topmost one.
fn resolve(be: &dyn ProcessBackend, query: &str) -> Result<ProcInfo> {
    let matches = be.find(query)?;
    let roots: Vec<&ProcInfo> =
        matches.iter().filter(|m| !matches.iter().any(|o| o.key.pid == m.ppid && o.key != m.key)).collect();
    match roots.as_slice() {
        [] => bail!("no process matches '{query}'"),
        [one] => Ok((*one).clone()),
        many => {
            let list: Vec<String> = many.iter().map(|m| format!("  {} {}", m.key.pid, m.name)).collect();
            bail!("'{query}' matches several processes; pass a PID instead:\n{}", list.join("\n"))
        }
    }
}

fn ms(d: Duration) -> String {
    format!("{:.1} ms", d.as_secs_f64() * 1000.0)
}

fn print_mem(label: &str, m: &qs_platform::MemStats) {
    let swapped = m.swapped.map(|s| format!(", {} swapped", human_bytes(s))).unwrap_or_default();
    println!("{label}{} in RAM, {} private{swapped}", human_bytes(m.resident), human_bytes(m.private));
}

fn thaw_group(be: &dyn ProcessBackend, journal: &mut Journal, group: &Group) -> Result<usize> {
    let mut thawed = 0;
    for t in be.group_targets(group) {
        let owed = journal.count_for(&t)?;
        // Not frozen by us: resume once anyway. A no-op if it isn't suspended at all.
        for _ in 0..owed.max(1) {
            if be.thaw_target(&t)? {
                thawed += 1;
            }
        }
        for _ in 0..owed {
            journal.thawed(&t)?;
        }
    }
    Ok(thawed)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let be = backend();
    let be = be.as_ref();

    match cli.cmd {
        Cmd::Ps { filter } => {
            let mut all = be.list()?;
            if let Some(f) = filter {
                let f = f.to_ascii_lowercase();
                all.retain(|p| p.name.to_ascii_lowercase().contains(&f));
            }
            all.sort_by_key(|p| p.name.to_ascii_lowercase());
            for p in all {
                println!("{:>7} {:>7}  {}", p.key.pid, p.ppid, p.name);
            }
        }
        Cmd::Tree { target } => {
            let root = resolve(be, &target)?;
            let group = be.peek(root.key)?;
            for m in &group.members {
                let indent = if m.key == group.root { "" } else { "  └ " };
                println!("{indent}{} ({})", m.name, m.key.pid);
            }
            print_mem("holds ", &be.mem_stats(&group)?);
            if let Some(cg) = &group.cgroup {
                println!("cgroup {}", cg.display());
            }
        }
        Cmd::Stats { target } => {
            let root = resolve(be, &target)?;
            let group = be.peek(root.key)?;
            print_mem(&format!("{} ({} processes): ", group.root_name(), group.members.len()), &be.mem_stats(&group)?);
        }
        Cmd::Freeze { target, evict, force } => {
            let mut journal = Journal::open_default()?;
            let root = resolve(be, &target)?;
            let group = be.adopt(root.key)?;
            if !force {
                for t in be.group_targets(&group) {
                    if journal.count_for(&t)? > 0 {
                        bail!(
                            "{} is already frozen (qs thaw {} to resume, or --force)",
                            group.root_name(),
                            root.key.pid
                        );
                    }
                }
            }
            let report = be.freeze(&group, &mut journal).context("freeze failed; nothing was left frozen")?;
            println!(
                "froze {} ({} of {} processes) in {}",
                group.root_name(),
                group.members.len() - report.skipped.len(),
                group.members.len(),
                ms(report.elapsed)
            );
            for (p, why) in &report.skipped {
                println!("  left running: {} ({}): {why}", p.name, p.key.pid);
            }
            if evict {
                let r = be.evict(&group)?;
                print_mem("before evict: ", &r.before);
                print_mem("after evict:  ", &r.after);
                println!("evicted in {}", ms(r.elapsed));
                if let Some(n) = r.note {
                    println!("  note: {n}");
                }
            }
            println!("journal: {}", journal.path().display());
        }
        Cmd::Evict { target } => {
            let root = resolve(be, &target)?;
            let group = be.peek(root.key)?;
            let r = be.evict(&group)?;
            print_mem("before: ", &r.before);
            print_mem("after:  ", &r.after);
            println!("evicted in {}", ms(r.elapsed));
            if let Some(n) = r.note {
                println!("  note: {n}");
            }
        }
        Cmd::Thaw { target, no_prefetch } => {
            let mut journal = Journal::open_default()?;
            let root = resolve(be, &target)?;
            let group = be.peek(root.key)?;
            if !no_prefetch {
                let p = be.prefetch(&group)?;
                println!("prefetch requested {} in {}", human_bytes(p.bytes_requested), ms(p.elapsed));
                if let Some(n) = p.note {
                    println!("  note: {n}");
                }
            }
            let t0 = std::time::Instant::now();
            let n = thaw_group(be, &mut journal, &group)?;
            println!("thawed {} ({n} targets) in {}", group.root_name(), ms(t0.elapsed()));
            journal.compact_if_idle()?;
        }
        Cmd::Status => {
            let journal = Journal::open_default()?;
            let out = journal.outstanding()?;
            if out.is_empty() {
                println!("nothing frozen");
            }
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
            for o in out {
                let mins = now.saturating_sub(o.since_ms) / 60_000;
                println!("{}  frozen ×{} for {mins} min", o.target, o.count);
            }
        }
        Cmd::Panic => {
            let mut journal = Journal::open_default()?;
            let mut failed = 0;
            for o in journal.outstanding()? {
                let mut gone = false;
                for _ in 0..o.count {
                    match be.thaw_target(&o.target) {
                        Ok(true) => {}
                        Ok(false) => gone = true,
                        Err(e) => {
                            eprintln!("could not thaw {}: {e}", o.target);
                            failed += 1;
                            break;
                        }
                    }
                    journal.thawed(&o.target)?;
                }
                println!("{} {}", if gone { "gone:  " } else { "thawed:" }, o.target);
            }
            journal.compact_if_idle()?;
            // Bring back windows the QuickSwitch app hid, and mark its sessions as running.
            #[cfg(windows)]
            {
                let store = qs_store::SessionStore::open_default();
                let mut sessions = store.load();
                for s in sessions.iter_mut().filter(|s| s.frozen_at_ms.is_some()) {
                    qs_platform_windows::desktop::show_windows(&s.windows);
                    if s.muted {
                        let pids: Vec<u32> = s.members.iter().map(|m| m.pid).collect();
                        let _ = qs_platform_windows::audio::set_muted(&pids, false);
                        s.muted = false;
                    }
                    s.sleep_frozen = false;
                    s.windows.clear();
                    s.frozen_at_ms = None;
                    s.evicted = false;
                }
                store.save(&sessions)?;
            }
            // Linux: whatever the journal says (it may be gone or stale), every QuickSwitch scope
            // the kernel reports as frozen is thawed too, and the sound of frozen sessions comes
            // back. The running QuickSwitch notices on its next tick.
            #[cfg(target_os = "linux")]
            {
                for cg in qs_platform_linux::qs_scopes() {
                    if qs_platform_linux::kernel_frozen(&cg) == Some(true) {
                        match qs_platform_linux::thaw_cgroup(&cg) {
                            Ok(_) => println!("thawed: cgroup {}", cg.display()),
                            Err(e) => {
                                eprintln!("could not thaw {}: {e}", cg.display());
                                failed += 1;
                            }
                        }
                    }
                }
                let store = qs_store::SessionStore::open_default();
                let mut sessions = store.load();
                for s in sessions.iter_mut().filter(|s| s.muted) {
                    let mut pids: Vec<u32> = s.members.iter().map(|m| m.pid).collect();
                    if let Some(cg) = &s.cgroup {
                        pids.extend(qs_platform_linux::cgroup_procs(cg));
                    }
                    let _ = qs_platform_linux::audio::set_muted(&pids, false);
                    s.muted = false;
                }
                store.save(&sessions)?;
            }
            if failed > 0 {
                bail!("{failed} target(s) could not be thawed; see above");
            }
        }
    }
    Ok(())
}
