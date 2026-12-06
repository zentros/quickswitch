//! Desktop integration: windows, focus, Job Objects and launching (ARCHITECTURE §4.1).

use crate::{Handle, last_error, open};
use qs_platform::{Error, Result};
use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicProcessIdList,
    QueryInformationJobObject,
};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateProcessW, GetExitCodeProcess, INFINITE, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE, QueryFullProcessImageNameW, ResumeThread,
    STARTUPINFOW, WaitForSingleObject,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, VK_MENU, keybd_event};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, EnumWindows, GetClassNameW, GetForegroundWindow,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, SMTO_ABORTIFHUNG, SW_HIDE,
    SW_RESTORE, SW_SHOW, SendMessageTimeoutW, SetForegroundWindow, ShowWindow, ShowWindowAsync, WM_NULL,
};

/// A window handle stored as an integer so it can be persisted and sent across threads.
pub type WindowId = isize;

/// The process that owns the foreground window, with that window and its title.
pub fn foreground() -> Option<(u32, WindowId, String)> {
    // SAFETY: trivial FFI calls; a null window is handled.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        (pid != 0).then(|| (pid, hwnd as WindowId, window_title(hwnd as WindowId)))
    }
}

pub fn window_title(w: WindowId) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: buf is valid for its length.
    let n = unsafe { GetWindowTextW(w as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

struct EnumCtx {
    pids: HashSet<u32>,
    found: Vec<WindowId>,
}

unsafe extern "system" fn collect_visible(hwnd: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: lparam is the &mut EnumCtx passed to EnumWindows below, alive for the whole enumeration.
    let ctx = unsafe { &mut *(lparam as *mut EnumCtx) };
    let mut pid = 0u32;
    // SAFETY: hwnd comes from the system enumeration.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    // SAFETY: as above.
    if ctx.pids.contains(&pid) && unsafe { IsWindowVisible(hwnd) } != 0 {
        ctx.found.push(hwnd as WindowId);
    }
    1
}

/// The process that owns a window.
pub fn window_pid(w: WindowId) -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: plain FFI; an invalid handle yields 0.
    unsafe { GetWindowThreadProcessId(w as HWND, &mut pid) };
    (pid != 0).then_some(pid)
}

pub fn is_window(w: WindowId) -> bool {
    // SAFETY: IsWindow accepts any value.
    unsafe { IsWindow(w as HWND) != 0 }
}

pub fn is_visible(w: WindowId) -> bool {
    // SAFETY: IsWindowVisible accepts any value.
    unsafe { IsWindowVisible(w as HWND) != 0 }
}

/// Visible top-level windows owned by any of `pids`.
pub fn visible_windows(pids: &[u32]) -> Vec<WindowId> {
    let mut ctx = EnumCtx { pids: pids.iter().copied().collect(), found: Vec::new() };
    // SAFETY: the callback only touches ctx, which outlives the call.
    unsafe { EnumWindows(Some(collect_visible), &mut ctx as *mut EnumCtx as LPARAM) };
    ctx.found
}

unsafe extern "system" fn collect_all(hwnd: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: lparam is the &mut Vec passed by top_windows, alive for the whole enumeration.
    let out = unsafe { &mut *(lparam as *mut Vec<(WindowId, u32)>) };
    let mut pid = 0u32;
    // SAFETY: hwnd comes from the system enumeration.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    // SAFETY: as above.
    if pid != 0 && unsafe { IsWindowVisible(hwnd) } != 0 && !window_title(hwnd as WindowId).is_empty() {
        out.push((hwnd as WindowId, pid));
    }
    1
}

unsafe extern "system" fn taskbar_each(hwnd: HWND, show: LPARAM) -> i32 {
    let mut buf = [0u16; 64];
    // SAFETY: hwnd comes from the system enumeration; buf is large enough for the class names
    // compared below.
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    if class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd" {
        let show = show != 0;
        // SAFETY: as above.
        unsafe {
            if (IsWindowVisible(hwnd) != 0) != show {
                ShowWindow(hwnd, if show { SW_SHOW } else { SW_HIDE });
            }
        }
    }
    1
}

/// Shows or hides the Windows taskbar on every monitor (console mode). Hiding doesn't change any
/// setting: restarting Explorer, or this with `true`, brings it back.
pub fn set_taskbar_visible(show: bool) {
    // SAFETY: the callback only reads the window class and toggles visibility.
    unsafe { EnumWindows(Some(taskbar_each), show as LPARAM) };
}

/// Every visible, titled top-level window with its owning process, front to back.
pub fn top_windows() -> Vec<(WindowId, u32)> {
    let mut out: Vec<(WindowId, u32)> = Vec::new();
    // SAFETY: the callback only touches `out`, which outlives the call.
    unsafe { EnumWindows(Some(collect_all), &mut out as *mut Vec<(WindowId, u32)> as LPARAM) };
    out
}

/// Hides the windows (which also removes their taskbar buttons) and waits until they are gone.
///
/// Must run *before* freezing: the owning thread performs the hide, so a suspended game never would.
/// Returns the windows that were hidden, to show them again on resume.
pub fn hide_windows(pids: &[u32], timeout: Duration) -> Vec<WindowId> {
    let windows = visible_windows(pids);
    for &w in &windows {
        // SAFETY: posting a show command to a window handle is harmless even if it just closed.
        unsafe { ShowWindowAsync(w as HWND, SW_HIDE) };
    }
    let deadline = Instant::now() + timeout;
    // SAFETY: IsWindowVisible on any handle value is safe.
    while windows.iter().any(|&w| unsafe { IsWindowVisible(w as HWND) } != 0) && Instant::now() < deadline {
        sleep(Duration::from_millis(5));
    }
    windows
}

/// Shows previously hidden windows. Call after thawing.
pub fn show_windows(windows: &[WindowId]) {
    for &w in windows {
        // SAFETY: as in hide_windows.
        unsafe {
            if IsWindow(w as HWND) != 0 {
                ShowWindowAsync(w as HWND, SW_SHOW);
            }
        }
    }
}

/// Brings a window to the front. Windows only lets the foreground process (or one it allowed)
/// do this; if refused, a synthetic Alt tap unlocks it, the standard workaround.
pub fn focus(w: WindowId) -> bool {
    let hwnd = w as HWND;
    // SAFETY: plain FFI calls on a window handle.
    unsafe {
        if IsWindow(hwnd) == 0 {
            return false;
        }
        // Full-screen games minimize themselves when they lose focus.
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd) != 0 {
            return true;
        }
        // Borrow the current foreground thread's input state, which carries the right to switch.
        // Only if that thread answers: with input attached, switching sends it activation
        // messages and waits, so attaching to a frozen game's window would hang this thread.
        let fg = GetForegroundWindow();
        let fg_thread = GetWindowThreadProcessId(fg, null_mut());
        let me = GetCurrentThreadId();
        let mut answer = 0usize;
        let responsive =
            !fg.is_null() && SendMessageTimeoutW(fg, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 150, &mut answer) != 0;
        if responsive && fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, 1) != 0 {
            BringWindowToTop(hwnd);
            let ok = SetForegroundWindow(hwnd) != 0;
            AttachThreadInput(me, fg_thread, 0);
            if ok {
                return true;
            }
        }
        keybd_event(VK_MENU as u8, 0, 0, 0);
        keybd_event(VK_MENU as u8, 0, KEYEVENTF_KEYUP, 0);
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd) != 0
    }
}

/// Lets any process take the foreground. A launcher calls this so the agent can focus the game.
pub fn allow_any_foreground() {
    // SAFETY: trivial FFI call.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// Brings the first visible window of any of `pids` to the front.
pub fn focus_process(pids: &[u32]) -> bool {
    visible_windows(pids).first().is_some_and(|&w| focus(w))
}

/// Full path of a process's executable.
pub fn exe_path(pid: u32) -> Option<PathBuf> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut buf = vec![0u16; 32_768];
    let mut len = buf.len() as u32;
    // SAFETY: buf/len describe a valid buffer.
    if unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

/// Blocks until the process exits. Returns its exit code, or `None` if it can't be opened.
pub fn wait_for_exit(pid: u32) -> Option<u32> {
    use windows_sys::Win32::System::Threading::PROCESS_SYNCHRONIZE;
    let h = open(pid, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    wait_handle(&h)
}

fn wait_handle(h: &Handle) -> Option<u32> {
    // SAFETY: h is a live process handle with SYNCHRONIZE.
    if unsafe { WaitForSingleObject(h.0, INFINITE) } != WAIT_OBJECT_0 {
        return None;
    }
    let mut code = 0u32;
    // SAFETY: as above.
    (unsafe { GetExitCodeProcess(h.0, &mut code) } != 0).then_some(code)
}

/// A Job Object used purely to *track* a game's processes: every child the game starts joins it
/// automatically, even after the launcher that started it exits. No limits are set, and the
/// game is never killed when the job closes.
pub struct Job(Handle);

impl Job {
    pub fn new() -> Result<Self> {
        // SAFETY: null attributes and name are allowed.
        let h = unsafe { CreateJobObjectW(null(), null()) };
        if h.is_null() {
            return Err(Error::os("CreateJobObjectW", last_error()));
        }
        Ok(Job(Handle(h)))
    }

    pub fn assign(&self, pid: u32) -> Result<()> {
        let p = open(pid, PROCESS_SET_QUOTA | PROCESS_TERMINATE)?;
        // SAFETY: both handles are live and have the required rights.
        if unsafe { AssignProcessToJobObject(self.0.0, p.0) } == 0 {
            return Err(Error::os("AssignProcessToJobObject", last_error()));
        }
        Ok(())
    }

    /// PIDs currently in the job.
    pub fn pids(&self) -> Vec<u32> {
        const MAX: usize = 4096;
        let mut buf = vec![0usize; MAX + 2];
        // SAFETY: buf is large enough for the header plus MAX ids and correctly aligned for usize.
        unsafe {
            let ok = QueryInformationJobObject(
                self.0.0,
                JobObjectBasicProcessIdList,
                buf.as_mut_ptr().cast::<c_void>(),
                (buf.len() * size_of::<usize>()) as u32,
                null_mut(),
            );
            if ok == 0 {
                return Vec::new();
            }
            let list = &*(buf.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST);
            let n = (list.NumberOfProcessIdsInList as usize).min(MAX);
            std::slice::from_raw_parts(list.ProcessIdList.as_ptr(), n).iter().map(|&p| p as u32).collect()
        }
    }
}

/// A process created suspended, so it can join a Job before running any code.
pub struct Spawned {
    pub pid: u32,
    process: Handle,
    thread: Handle,
}

impl Spawned {
    pub fn resume(&self) {
        // SAFETY: thread is the process's suspended primary thread.
        unsafe { ResumeThread(self.thread.0) };
    }

    pub fn wait(&self) -> Option<u32> {
        wait_handle(&self.process)
    }
}

/// Starts `command_line` (a full Windows command line, program first) suspended, inheriting this
/// process's environment and working directory. Launchers such as Steam set both up for the game.
pub fn spawn_suspended(command_line: &str) -> Result<Spawned> {
    let mut cmd: Vec<u16> = command_line.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: plain old data.
    let mut si: STARTUPINFOW = unsafe { zeroed() };
    si.cb = size_of::<STARTUPINFOW>() as u32;
    // SAFETY: plain old data.
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: cmd is a mutable, NUL-terminated buffer as CreateProcessW requires; other pointers are valid or null.
    let ok = unsafe {
        CreateProcessW(null(), cmd.as_mut_ptr(), null(), null(), 0, CREATE_SUSPENDED, null(), null(), &si, &mut pi)
    };
    if ok == 0 {
        return Err(Error::os("CreateProcessW", last_error()));
    }
    Ok(Spawned { pid: pi.dwProcessId, process: Handle(pi.hProcess), thread: Handle(pi.hThread) })
}

/// Ends a process immediately (works on frozen processes). Used only when the user chooses
/// "Quit game" for a frozen game.
pub fn terminate(key: qs_platform::ProcKey) -> Result<()> {
    use windows_sys::Win32::System::Threading::TerminateProcess;
    let h = crate::open_key(key, PROCESS_TERMINATE)?;
    // SAFETY: h has PROCESS_TERMINATE.
    if unsafe { TerminateProcess(h.0, 1) } == 0 {
        return Err(Error::os("TerminateProcess", last_error()));
    }
    Ok(())
}
