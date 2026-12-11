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
    /// Service: list the games the QuickSwitch service tracks.
    Sessions,
    /// Service: suspend a session (by id from `qs sessions`).
    Suspend {
        id: u64,
        /// Wait until the kernel confirms it.
        #[arg(long)]
        wait: bool,
    },
    /// Service: resume a session.
    Resume {
        id: u64,
        #[arg(long)]
        wait: bool,
    },
    /// Service: what the controller shortcut does (suspend the game in front, or resume).
    Toggle,
    /// Service: end a session for good. Unsaved progress is lost.
    Close { id: u64 },
    /// Service: RAM, swap and video memory, and what each session holds.
    Mem,
}

#[cfg(target_os = "linux")]
fn service(req: qs_ipc::service::ServiceRequest) -> Result<qs_ipc::service::ServiceReply> {
    let mut c = qs_ipc::service::client::Client::connect()
        .context("the QuickSwitch service isn't running (systemctl --user start quickswitch)")?;
    Ok(c.call(&req)?)
}

#[cfg(target_os = "linux")]
fn print_sessions(sessions: &[qs_ipc::service::SessionInfo]) {
    if sessions.is_empty() {
        println!("no games (start them from Steam with 'qs-wrap %command%' in their launch options)");
    }
    for s in sessions {
        let vram = s.vram.map(|v| format!(", VRAM {}", human_bytes(v))).unwrap_or_default();
        let err = s.last_error.as_ref().map(|e| format!("  [last error: {e}]")).unwrap_or_default();
        println!(
            "{:>3}  {:<12} {}  (RAM {}, swap {}{vram}, {} processes){err}",
            s.id,
            s.state.label(),
            s.title,
            human_bytes(s.resident),
            human_bytes(s.swapped),
            s.processes
        );
    }
}

/// Sends a suspend/resume and, with `wait`, polls until the session leaves its transition.
#[cfg(target_os = "linux")]
fn transition(req: qs_ipc::service::ServiceRequest, id: u64, wait: bool) -> Result<()> {
    use qs_ipc::service::{ServiceReply, ServiceRequest};
    let t0 = std::time::Instant::now();
    match service(req)? {
        ServiceReply::Accepted { state, .. } => println!("accepted: {state}"),
        ServiceReply::Busy { state, .. } => bail!("busy ({state}); the request was dropped, not queued"),
        ServiceReply::Error { message } => bail!(message),
        other => bail!("unexpected answer: {other:?}"),
    }
    if !wait {
        return Ok(());
    }
    loop {
        std::thread::sleep(Duration::from_millis(5));
        if let ServiceReply::Session { session } = service(ServiceRequest::Status { id })?
            && !session.state.busy()
        {
            println!("{} in {}", session.state, ms(t0.elapsed()));
            if let Some(e) = session.last_error {
                bail!(e);
            }
            break;
        }
        if t0.elapsed() > Duration::from_secs(15) {
            bail!("no answer within 15 s");
        }
    }
    Ok(())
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
                // Steam's own game scopes too: the service suspends games in them.
                for cg in qs_platform_linux::game_scopes() {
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
        #[cfg(target_os = "linux")]
        Cmd::Sessions => match service(qs_ipc::service::ServiceRequest::List)? {
            qs_ipc::service::ServiceReply::Sessions { sessions } => print_sessions(&sessions),
            other => bail!("unexpected answer: {other:?}"),
        },
        #[cfg(target_os = "linux")]
        Cmd::Suspend { id, wait } => transition(qs_ipc::service::ServiceRequest::Suspend { id }, id, wait)?,
        #[cfg(target_os = "linux")]
        Cmd::Resume { id, wait } => transition(qs_ipc::service::ServiceRequest::Resume { id }, id, wait)?,
        #[cfg(target_os = "linux")]
        Cmd::Toggle => println!("{:?}", service(qs_ipc::service::ServiceRequest::Toggle)?),
        #[cfg(target_os = "linux")]
        Cmd::Close { id } => match service(qs_ipc::service::ServiceRequest::Terminate { id })? {
            qs_ipc::service::ServiceReply::Ok => println!("closed"),
            other => bail!("{other:?}"),
        },
        #[cfg(target_os = "linux")]
        Cmd::Mem => match service(qs_ipc::service::ServiceRequest::Memory)? {
            qs_ipc::service::ServiceReply::Memory { memory: m, sessions } => {
                println!("RAM  {} free of {}", human_bytes(m.ram_available), human_bytes(m.ram_total));
                println!("swap {} free of {}", human_bytes(m.swap_free), human_bytes(m.swap_total));
                match (m.vram_used, m.vram_total) {
                    (Some(u), Some(t)) => println!("VRAM {} used of {}", human_bytes(u), human_bytes(t)),
                    _ => println!("VRAM unknown (no NVML or DRM counters)"),
                }
                print_sessions(&sessions);
            }
            other => bail!("unexpected answer: {other:?}"),
        },
        #[cfg(not(target_os = "linux"))]
        Cmd::Sessions | Cmd::Suspend { .. } | Cmd::Resume { .. } | Cmd::Toggle | Cmd::Close { .. } | Cmd::Mem => {
            bail!("the QuickSwitch service runs on Linux")
        }
    }
    Ok(())
}
