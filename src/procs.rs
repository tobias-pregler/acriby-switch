//! Finding and closing the Riot Client's and Riot games' processes.
//!
//! Each process is opened once, when it is found, and the handle is kept until it has been
//! checked, waited for and, if need be, ended. A handle pins the process object, so a process that
//! exits in the meantime can never be confused with a new one that reuses its PID.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_ACCESS_RIGHTS,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};

/// A running process, held open.
pub struct Process {
    pub pid: u32,
    /// The executable's file name.
    pub name: String,
    /// The executable's full path, when Windows lets us read it.
    pub image: Option<PathBuf>,
    handle: Option<HANDLE>,
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
}

impl Process {
    /// Named one of `names` (ignoring case).
    pub fn is(&self, names: &[&str]) -> bool {
        names.iter().any(|n| n.eq_ignore_ascii_case(&self.name))
    }

    /// Its executable lies inside `dir`.
    pub fn inside(&self, dir: &Path) -> bool {
        let Some(image) = &self.image else { return false };
        let p = image.to_string_lossy().to_lowercase();
        let d = dir.to_string_lossy().to_lowercase();
        let d = d.trim_end_matches('\\');
        p.starts_with(d) && p[d.len()..].starts_with('\\')
    }

    /// Waits up to `timeout` for it to exit. True once it has.
    fn wait(&self, timeout: Duration) -> bool {
        let Some(h) = self.handle else { return false };
        unsafe { WaitForSingleObject(h, timeout.as_millis().min(u32::MAX as u128) as u32) == WAIT_OBJECT_0 }
    }

    fn terminate(&self) {
        if let Some(h) = self.handle {
            unsafe {
                let _ = TerminateProcess(h, 1);
            }
        }
    }
}

fn open(pid: u32) -> Option<HANDLE> {
    let full = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
    let watch = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    let try_open = |access: PROCESS_ACCESS_RIGHTS| unsafe { OpenProcess(access, false, pid).ok() };
    try_open(full).or_else(|| try_open(watch))
}

fn image_of(h: HANDLE) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

/// Every running process whose executable name `wanted` accepts, opened, in one pass over one
/// snapshot. PID 0 (System Idle) and 4 (System) are never included.
pub fn scan(wanted: impl Fn(&str) -> bool) -> Vec<Process> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let end = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..end]);
            if e.th32ProcessID > 4 && wanted(&name) {
                let handle = open(e.th32ProcessID);
                let image = handle.and_then(image_of);
                out.push(Process { pid: e.th32ProcessID, name, image, handle });
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Processes named one of `names` and inside `dir`.
pub fn find(names: &[&str], dir: &Path) -> Vec<Process> {
    scan(|n| names.iter().any(|x| x.eq_ignore_ascii_case(n))).into_iter().filter(|p| p.inside(dir)).collect()
}

/// Visible top-level windows owned by these processes.
pub fn windows_of(procs: &[Process]) -> Vec<HWND> {
    struct Ctx {
        pids: Vec<u32>,
        out: Vec<HWND>,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::core::BOOL {
        let ctx = unsafe { &mut *(l.0 as *mut Ctx) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        if ctx.pids.contains(&pid) && unsafe { IsWindowVisible(h) }.as_bool() {
            ctx.out.push(h);
        }
        true.into()
    }
    let mut ctx = Ctx { pids: procs.iter().map(|p| p.pid).collect(), out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

/// Waits until every process has exited, up to `timeout` in all. True when they all did.
fn wait_all(procs: &[Process], timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    procs.iter().all(|p| p.wait(deadline.saturating_duration_since(Instant::now())))
}

/// Asks each process's windows to close (like clicking X), waits up to `grace`, then ends
/// whatever is still running. True when every process is gone afterwards.
pub fn close(procs: &[Process], grace: Duration) -> bool {
    if procs.is_empty() {
        return true;
    }
    if !grace.is_zero() {
        for h in windows_of(procs) {
            unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if wait_all(procs, grace) {
            return true;
        }
    }
    for p in procs {
        if !p.wait(Duration::ZERO) {
            p.terminate();
        }
    }
    wait_all(procs, Duration::from_secs(10))
}

/// A running game and its processes, held open.
pub struct Running {
    pub name: String,
    pub procs: Vec<Process>,
}

/// Groups processes under their game's name, keeping the order names were first seen.
pub fn group(found: impl IntoIterator<Item = (String, Process)>) -> Vec<Running> {
    let mut out: Vec<Running> = Vec::new();
    for (name, p) in found {
        match out.iter_mut().find(|r| r.name == name) {
            Some(r) => r.procs.push(p),
            None => out.push(Running { name, procs: vec![p] }),
        }
    }
    out
}

/// The first folder below `dir` that `image` lies in (`C:\lib\common\Game\bin\game.exe` with
/// `dir` = `C:\lib\common` gives `Game`).
pub fn folder_below(dir: &Path, image: &Path) -> Option<String> {
    let d = dir.to_string_lossy();
    let d = d.trim_end_matches('\\');
    let i = image.to_string_lossy();
    if !i.to_lowercase().starts_with(&d.to_lowercase()) {
        return None;
    }
    let tail = i.get(d.len()..)?.strip_prefix('\\')?;
    let (first, more) = tail.split_once('\\')?;
    (!first.is_empty() && !more.is_empty()).then(|| first.to_string())
}
